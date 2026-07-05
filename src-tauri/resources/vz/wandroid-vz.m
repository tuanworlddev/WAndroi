// wandroid-vz — production Linux microVM launcher for WAndroid v2.0.
//
// Boots a Linux kernel under macOS Virtualization.framework with virtio-net
// (NAT), an optional virtio-blk rootfs disk, a virtio console, and a vsock
// device. Runs until killed; streams the guest console to stdout so the
// parent (core/microvm.rs) can watch boot progress and parse the guest IP.
//
// Only the ad-hoc `com.apple.security.virtualization` entitlement is required
// (NAT/vsock/virtio-blk verified allowed without provisioning — see
// docs/research/containerized-android-microvm.md).
//
// Usage:
//   wandroid-vz <kernel> <initrd> <ram_mb> <cpus> <cmdline> [disk] [options]
//
// Options (all optional, appended after the positional args — the original
// 5/6-arg form keeps working unchanged):
//   --ctl <path>        control UNIX socket: line commands from the host
//                       (pause / resume / save <file> / balloon <mb> /
//                        vsock-listen <tcp_port> <vsock_port> / status / stop)
//   --state-dir <dir>   persist MAC + VZ machine identifier here so a later
//                       --restore run can rebuild the IDENTICAL configuration
//                       (required by VZ state restore)
//   --restore <file>    restore machine state from <file> (written by `save`)
//                       instead of a cold boot, then resume
//   --share <tag>=<dir> attach a virtio-fs share of host <dir> as <tag>
//
// Snapshot support (macOS 14+): `pause` + `save` freeze the VM's memory/device
// state to a file; a fresh process with the same positional args + --state-dir
// and --restore brings it back in seconds instead of a full Android boot.
#import <Virtualization/Virtualization.h>
#import <Foundation/Foundation.h>
#import <sys/socket.h>
#import <sys/un.h>
#import <netinet/in.h>
#import <netinet/tcp.h>
#import <arpa/inet.h>
#import <unistd.h>
#import <pthread.h>

static VZVirtualMachine *g_vm = nil;
static dispatch_queue_t g_q = nil;

@interface Delegate : NSObject <VZVirtualMachineDelegate>
@end
@implementation Delegate
- (void)virtualMachine:(VZVirtualMachine *)vm didStopWithError:(NSError *)error {
    fprintf(stderr, "[vz] guest stopped: %s\n", error ? error.localizedDescription.UTF8String : "clean");
    exit(error ? 1 : 0);
}
- (void)guestDidStopVirtualMachine:(VZVirtualMachine *)vm {
    fprintf(stderr, "[vz] guest powered off\n");
    exit(0);
}
@end

// ---- small helpers ---------------------------------------------------------

static void reply(int fd, NSString *s) {
    NSString *line = [s hasSuffix:@"\n"] ? s : [s stringByAppendingString:@"\n"];
    write(fd, line.UTF8String, strlen(line.UTF8String));
}

// Pump bytes fd_in → fd_out until EOF/error. Used by the vsock↔TCP bridge.
static void *pump(void *arg) {
    int *fds = arg; // [in, out]
    char buf[64 * 1024];
    ssize_t n;
    while ((n = read(fds[0], buf, sizeof buf)) > 0) {
        ssize_t off = 0;
        while (off < n) {
            ssize_t w = write(fds[1], buf + off, n - off);
            if (w <= 0) goto done;
            off += w;
        }
    }
done:
    // Half-close so the peer's reader sees EOF; the sibling pump closes the rest.
    shutdown(fds[1], SHUT_WR);
    shutdown(fds[0], SHUT_RD);
    free(fds);
    return NULL;
}

static void bridge(int a, int b) {
    int *f1 = malloc(2 * sizeof(int)), *f2 = malloc(2 * sizeof(int));
    f1[0] = a; f1[1] = b; f2[0] = b; f2[1] = a;
    pthread_t t1, t2;
    pthread_create(&t1, NULL, pump, f1);
    pthread_create(&t2, NULL, pump, f2);
    pthread_detach(t1);
    pthread_detach(t2);
}

// ---- vsock → TCP forwarder (host side of adb-over-vsock) -------------------
//
// Listens on 127.0.0.1:<tcp_port>; each accepted connection is bridged to
// guest vsock port <vsock_port>. Must live in THIS process: vsock connections
// only exist through the VZVirtualMachine object.

typedef struct { int tcp_port; unsigned vsock_port; } fwd_args;

// Retain vsock connection objects so their fds stay valid while bridged.
static NSMutableArray *g_vsock_conns = nil;

static void *vsock_forward_thread(void *arg) {
    fwd_args *fa = arg;
    int lfd = socket(AF_INET, SOCK_STREAM, 0);
    int one = 1;
    setsockopt(lfd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in sa = {0};
    sa.sin_family = AF_INET;
    sa.sin_port = htons(fa->tcp_port);
    sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (bind(lfd, (struct sockaddr *)&sa, sizeof sa) != 0 || listen(lfd, 16) != 0) {
        fprintf(stderr, "[vz] vsock-listen: bind/listen 127.0.0.1:%d failed: %s\n",
                fa->tcp_port, strerror(errno));
        close(lfd);
        free(fa);
        return NULL;
    }
    fprintf(stderr, "[vz] vsock-listen: 127.0.0.1:%d -> vsock:%u\n", fa->tcp_port, fa->vsock_port);
    for (;;) {
        int cfd = accept(lfd, NULL, NULL);
        if (cfd < 0) continue;
        int nd = 1;
        setsockopt(cfd, IPPROTO_TCP, TCP_NODELAY, &nd, sizeof nd);
        dispatch_async(g_q, ^{
            VZVirtioSocketDevice *dev = (VZVirtioSocketDevice *)g_vm.socketDevices.firstObject;
            [dev connectToPort:fa->vsock_port
                completionHandler:^(VZVirtioSocketConnection *conn, NSError *err) {
                    if (err || !conn) {
                        fprintf(stderr, "[vz] vsock connect %u failed: %s\n", fa->vsock_port,
                                err ? err.localizedDescription.UTF8String : "nil");
                        close(cfd);
                        return;
                    }
                    @synchronized(g_vsock_conns) { [g_vsock_conns addObject:conn]; }
                    bridge(cfd, conn.fileDescriptor);
                }];
        });
    }
    return NULL;
}

// ---- control socket ---------------------------------------------------------
//
// Line protocol, multiple commands per connection. Replies "ok[ <info>]" or
// "err <message>". VM calls hop onto the VM queue; the handler blocks the
// control connection (not the VM) until completion.

static NSString *run_on_vm(void (^op)(void (^done)(NSString *result))) {
    __block NSString *res = nil;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    dispatch_async(g_q, ^{
        op(^(NSString *r) {
            res = r;
            dispatch_semaphore_signal(sem);
        });
    });
    dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 120 * NSEC_PER_SEC));
    return res ?: @"err timeout";
}

static NSString *handle_cmd(NSString *line) {
    // `<cmd> [rest]` — rest is taken VERBATIM (paths may contain spaces, e.g.
    // "~/Library/Application Support/…"); numeric-arg commands split it.
    NSRange sp = [line rangeOfString:@" "];
    NSString *cmd = sp.location == NSNotFound ? line : [line substringToIndex:sp.location];
    NSString *rest = sp.location == NSNotFound
        ? @""
        : [[line substringFromIndex:sp.location + 1]
              stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];

    if ([cmd isEqualToString:@"status"]) {
        __block NSInteger st = -1;
        dispatch_sync(g_q, ^{ st = g_vm.state; });
        // VZVirtualMachineState: 0 stopped 1 running 2 paused 3 error 4 starting
        // 5 pausing 6 resuming 7 stopping 8 saving 9 restoring
        return [NSString stringWithFormat:@"ok state=%ld", (long)st];
    }
    if ([cmd isEqualToString:@"pause"]) {
        if (@available(macOS 14.0, *)) {
            __block NSInteger st = -1;
            dispatch_sync(g_q, ^{ st = g_vm.state; });
            if (st == VZVirtualMachineStatePaused) return @"ok already";
            return run_on_vm(^(void (^done)(NSString *)) {
                [g_vm pauseWithCompletionHandler:^(NSError *e) {
                    done(e ? [NSString stringWithFormat:@"err %@", e.localizedDescription] : @"ok");
                }];
            });
        }
        return @"err pause requires macOS 14";
    }
    if ([cmd isEqualToString:@"resume"]) {
        __block NSInteger st = -1;
        dispatch_sync(g_q, ^{ st = g_vm.state; });
        if (st == VZVirtualMachineStateRunning) return @"ok already";
        return run_on_vm(^(void (^done)(NSString *)) {
            [g_vm resumeWithCompletionHandler:^(NSError *e) {
                done(e ? [NSString stringWithFormat:@"err %@", e.localizedDescription] : @"ok");
            }];
        });
    }
    if ([cmd isEqualToString:@"save"] && rest.length) {
        if (@available(macOS 14.0, *)) {
            NSURL *url = [NSURL fileURLWithPath:rest];
            return run_on_vm(^(void (^done)(NSString *)) {
                [g_vm saveMachineStateToURL:url
                          completionHandler:^(NSError *e) {
                              done(e ? [NSString stringWithFormat:@"err %@", e.localizedDescription] : @"ok");
                          }];
            });
        }
        return @"err save requires macOS 14";
    }
    if ([cmd isEqualToString:@"balloon"] && rest.length) {
        unsigned long long mb = strtoull([rest UTF8String], NULL, 10);
        __block NSString *r = @"err no balloon device";
        dispatch_sync(g_q, ^{
            VZVirtioTraditionalMemoryBalloonDevice *b =
                (VZVirtioTraditionalMemoryBalloonDevice *)g_vm.memoryBalloonDevices.firstObject;
            if (b) {
                b.targetVirtualMachineMemorySize = mb * 1024ULL * 1024ULL;
                r = @"ok";
            }
        });
        return r;
    }
    if ([cmd isEqualToString:@"vsock-listen"] && rest.length) {
        int tcp_port = 0;
        unsigned vsock_port = 0;
        if (sscanf(rest.UTF8String, "%d %u", &tcp_port, &vsock_port) != 2)
            return @"err usage: vsock-listen <tcp_port> <vsock_port>";
        fwd_args *fa = malloc(sizeof *fa);
        fa->tcp_port = tcp_port;
        fa->vsock_port = vsock_port;
        pthread_t t;
        pthread_create(&t, NULL, vsock_forward_thread, fa);
        pthread_detach(t);
        return @"ok";
    }
    if ([cmd isEqualToString:@"stop"]) {
        return run_on_vm(^(void (^done)(NSString *)) {
            [g_vm stopWithCompletionHandler:^(NSError *e) {
                done(e ? [NSString stringWithFormat:@"err %@", e.localizedDescription] : @"ok");
            }];
        });
    }
    return @"err unknown command";
}

static void *ctl_thread(void *arg) {
    const char *path = arg;
    struct sockaddr_un sa = {0};
    // sun_path is 104 bytes on macOS; a silently truncated bind would listen on
    // the wrong path, so fail loudly instead.
    if (strlen(path) >= sizeof sa.sun_path) {
        fprintf(stderr, "[vz] ctl: path too long (>%zu): %s\n", sizeof sa.sun_path - 1, path);
        return NULL;
    }
    unlink(path);
    int lfd = socket(AF_UNIX, SOCK_STREAM, 0);
    sa.sun_family = AF_UNIX;
    strlcpy(sa.sun_path, path, sizeof sa.sun_path);
    if (bind(lfd, (struct sockaddr *)&sa, sizeof sa) != 0 || listen(lfd, 4) != 0) {
        fprintf(stderr, "[vz] ctl: bind %s failed: %s\n", path, strerror(errno));
        return NULL;
    }
    fprintf(stderr, "[vz] ctl: listening on %s\n", path);
    for (;;) {
        int cfd = accept(lfd, NULL, NULL);
        if (cfd < 0) continue;
        // Line loop; each command replies before the next is read.
        FILE *f = fdopen(cfd, "r");
        char buf[4096];
        while (f && fgets(buf, sizeof buf, f)) {
            NSString *line = [[NSString stringWithUTF8String:buf]
                stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
            if (!line.length) continue;
            @autoreleasepool { reply(cfd, handle_cmd(line)); }
        }
        if (f) fclose(f);
    }
    return NULL;
}

// ---- main -------------------------------------------------------------------

int main(int argc, const char **argv) {
    if (argc < 6) {
        fprintf(stderr, "usage: wandroid-vz kernel initrd ram_mb cpus cmdline [disk] "
                        "[--ctl p] [--state-dir d] [--restore f] [--share tag=dir]\n");
        return 2;
    }
    @autoreleasepool {
        NSString *kernel = [NSString stringWithUTF8String:argv[1]];
        NSString *initrd = [NSString stringWithUTF8String:argv[2]];
        uint64_t ramMB = strtoull(argv[3], NULL, 10);
        int cpus = atoi(argv[4]);
        NSString *cmdline = [NSString stringWithUTF8String:argv[5]];

        // Optional positional disk (argv[6] unless it's a --flag), then flags.
        NSString *disk = nil, *ctlPath = nil, *stateDir = nil, *restorePath = nil;
        const char *diskSync = NULL; // --disk-sync full|fsync|none
        NSMutableArray<NSString *> *shares = [NSMutableArray array];
        NSMutableArray<NSString *> *dataDisks = [NSMutableArray array]; // --disk extra virtio-blk
        int i = 6;
        if (argc > 6 && strncmp(argv[6], "--", 2) != 0 && strlen(argv[6]) > 0) {
            disk = [NSString stringWithUTF8String:argv[6]];
            i = 7;
        }
        for (; i < argc; i++) {
            NSString *a = [NSString stringWithUTF8String:argv[i]];
            if ([a isEqualToString:@"--ctl"] && i + 1 < argc)
                ctlPath = [NSString stringWithUTF8String:argv[++i]];
            else if ([a isEqualToString:@"--state-dir"] && i + 1 < argc)
                stateDir = [NSString stringWithUTF8String:argv[++i]];
            else if ([a isEqualToString:@"--restore"] && i + 1 < argc)
                restorePath = [NSString stringWithUTF8String:argv[++i]];
            else if ([a isEqualToString:@"--share"] && i + 1 < argc)
                [shares addObject:[NSString stringWithUTF8String:argv[++i]]];
            else if ([a isEqualToString:@"--disk-sync"] && i + 1 < argc)
                diskSync = argv[++i];
            else if ([a isEqualToString:@"--disk"] && i + 1 < argc)
                [dataDisks addObject:[NSString stringWithUTF8String:argv[++i]]];
            else {
                fprintf(stderr, "[vz] unknown option: %s\n", a.UTF8String);
                return 2;
            }
        }

        VZVirtualMachineConfiguration *cfg = [[VZVirtualMachineConfiguration alloc] init];
        cfg.CPUCount = cpus > 0 ? cpus : 2;
        cfg.memorySize = ramMB * 1024ULL * 1024ULL;

        // Stable platform identity. VZ restore requires the IDENTICAL
        // configuration, and the machine identifier + MAC are randomized per
        // process by default — persist them under --state-dir.
        VZGenericPlatformConfiguration *plat = [[VZGenericPlatformConfiguration alloc] init];
        if (stateDir) {
            [[NSFileManager defaultManager] createDirectoryAtPath:stateDir
                                      withIntermediateDirectories:YES
                                                       attributes:nil
                                                            error:nil];
            NSString *midPath = [stateDir stringByAppendingPathComponent:@"machine-id.bin"];
            NSData *mid = [NSData dataWithContentsOfFile:midPath];
            if (mid) {
                VZGenericMachineIdentifier *m =
                    [[VZGenericMachineIdentifier alloc] initWithDataRepresentation:mid];
                if (m) plat.machineIdentifier = m;
            } else {
                [plat.machineIdentifier.dataRepresentation writeToFile:midPath atomically:YES];
            }
        }
        cfg.platform = plat;

        VZLinuxBootLoader *boot = [[VZLinuxBootLoader alloc] initWithKernelURL:[NSURL fileURLWithPath:kernel]];
        boot.initialRamdiskURL = [NSURL fileURLWithPath:initrd];
        boot.commandLine = cmdline;
        cfg.bootLoader = boot;

        VZVirtioConsoleDeviceSerialPortConfiguration *serial = [[VZVirtioConsoleDeviceSerialPortConfiguration alloc] init];
        serial.attachment = [[VZFileHandleSerialPortAttachment alloc]
            initWithFileHandleForReading:[NSFileHandle fileHandleWithStandardInput]
            fileHandleForWriting:[NSFileHandle fileHandleWithStandardOutput]];
        cfg.serialPorts = @[serial];

        VZVirtioNetworkDeviceConfiguration *net = [[VZVirtioNetworkDeviceConfiguration alloc] init];
        net.attachment = [[VZNATNetworkDeviceAttachment alloc] init];
        if (stateDir) {
            NSString *macPath = [stateDir stringByAppendingPathComponent:@"mac.txt"];
            NSString *macStr = [NSString stringWithContentsOfFile:macPath
                                                         encoding:NSUTF8StringEncoding
                                                            error:nil];
            macStr = [macStr stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
            VZMACAddress *mac = macStr.length ? [[VZMACAddress alloc] initWithString:macStr] : nil;
            if (mac) {
                net.MACAddress = mac;
            } else {
                [net.MACAddress.string writeToFile:macPath
                                        atomically:YES
                                          encoding:NSUTF8StringEncoding
                                             error:nil];
            }
        }
        cfg.networkDevices = @[net];

        VZVirtioEntropyDeviceConfiguration *rng = [[VZVirtioEntropyDeviceConfiguration alloc] init];
        cfg.entropyDevices = @[rng];
        VZVirtioTraditionalMemoryBalloonDeviceConfiguration *balloon = [[VZVirtioTraditionalMemoryBalloonDeviceConfiguration alloc] init];
        cfg.memoryBalloonDevices = @[balloon];

        if (disk) {
            NSError *de = nil;
            VZDiskImageStorageDeviceAttachment *da;
            if (diskSync) {
                // Relaxed host sync for DISPOSABLE instance disks: guest fsync
                // stops forcing an APFS flush of the backing image, which turns
                // fsync-heavy Android I/O from ~100 ops/s into RAM-speed. A host
                // crash may lose recent writes — fine for recreatable instances,
                // NOT for the base image (caller's choice via --disk-sync).
                VZDiskImageSynchronizationMode m = VZDiskImageSynchronizationModeFull;
                if (!strcmp(diskSync, "fsync")) m = VZDiskImageSynchronizationModeFsync;
                else if (!strcmp(diskSync, "none")) m = VZDiskImageSynchronizationModeNone;
                da = [[VZDiskImageStorageDeviceAttachment alloc]
                    initWithURL:[NSURL fileURLWithPath:disk]
                       readOnly:NO
                    cachingMode:VZDiskImageCachingModeAutomatic
            synchronizationMode:m
                          error:&de];
            } else {
                da = [[VZDiskImageStorageDeviceAttachment alloc]
                    initWithURL:[NSURL fileURLWithPath:disk] readOnly:NO error:&de];
            }
            if (da) cfg.storageDevices = @[[[VZVirtioBlockDeviceConfiguration alloc] initWithAttachment:da]];
            else fprintf(stderr, "[vz] disk attach failed: %s\n", de.localizedDescription.UTF8String);
        }

        // Extra data disks (--disk, research/blk-baseline): appended as further
        // virtio-blk devices (/dev/vdb, …). readOnly:NO, automatic caching — the
        // default, so this measures the same host-UBC path the rootfs uses.
        if (dataDisks.count) {
            NSMutableArray *storage = [NSMutableArray arrayWithArray:cfg.storageDevices ?: @[]];
            for (NSString *dp in dataDisks) {
                NSError *de = nil;
                VZDiskImageStorageDeviceAttachment *da = [[VZDiskImageStorageDeviceAttachment alloc]
                    initWithURL:[NSURL fileURLWithPath:dp] readOnly:NO error:&de];
                if (da) [storage addObject:[[VZVirtioBlockDeviceConfiguration alloc] initWithAttachment:da]];
                else fprintf(stderr, "[vz] --disk attach failed (%s): %s\n",
                             dp.UTF8String, de.localizedDescription.UTF8String);
            }
            cfg.storageDevices = storage;
        }

        VZVirtioSocketDeviceConfiguration *vsock = [[VZVirtioSocketDeviceConfiguration alloc] init];
        cfg.socketDevices = @[vsock];

        // virtio-fs shares (D2): --share tag=/host/dir
        if (shares.count) {
            NSMutableArray *devs = [NSMutableArray array];
            for (NSString *s in shares) {
                NSRange eq = [s rangeOfString:@"="];
                if (eq.location == NSNotFound) {
                    fprintf(stderr, "[vz] bad --share (want tag=dir): %s\n", s.UTF8String);
                    return 2;
                }
                NSString *tag = [s substringToIndex:eq.location];
                NSString *dir = [s substringFromIndex:eq.location + 1];
                VZVirtioFileSystemDeviceConfiguration *fsd =
                    [[VZVirtioFileSystemDeviceConfiguration alloc] initWithTag:tag];
                VZSharedDirectory *sd =
                    [[VZSharedDirectory alloc] initWithURL:[NSURL fileURLWithPath:dir] readOnly:NO];
                fsd.share = [[VZSingleDirectoryShare alloc] initWithDirectory:sd];
                [devs addObject:fsd];
            }
            cfg.directorySharingDevices = devs;
        }

        NSError *err = nil;
        if (![cfg validateWithError:&err]) {
            fprintf(stderr, "[vz] invalid config: %s\n", err.localizedDescription.UTF8String);
            return 1;
        }
        // Snapshot capability report (macOS 14+): informative, not fatal —
        // records exactly which device combination blocks save/restore.
        if (@available(macOS 14.0, *)) {
            NSError *se = nil;
            if ([cfg validateSaveRestoreSupportWithError:&se])
                fprintf(stderr, "[vz] save/restore: supported\n");
            else
                fprintf(stderr, "[vz] save/restore: NOT supported: %s\n",
                        se.localizedDescription.UTF8String);
        }

        g_q = dispatch_queue_create("vz", DISPATCH_QUEUE_SERIAL);
        VZVirtualMachine *vm = [[VZVirtualMachine alloc] initWithConfiguration:cfg queue:g_q];
        g_vm = vm;
        g_vsock_conns = [NSMutableArray array];
        Delegate *del = [[Delegate alloc] init];
        dispatch_sync(g_q, ^{ vm.delegate = del; });

        if (ctlPath) {
            pthread_t t;
            pthread_create(&t, NULL, ctl_thread, strdup(ctlPath.UTF8String));
            pthread_detach(t);
        }

        if (restorePath) {
            if (@available(macOS 14.0, *)) {
                CFAbsoluteTime t0 = CFAbsoluteTimeGetCurrent();
                dispatch_sync(g_q, ^{
                    [vm restoreMachineStateFromURL:[NSURL fileURLWithPath:restorePath]
                                 completionHandler:^(NSError *e) {
                                     if (e) {
                                         fprintf(stderr, "[vz] restore failed: %s\n",
                                                 e.localizedDescription.UTF8String);
                                         exit(1);
                                     }
                                     [vm resumeWithCompletionHandler:^(NSError *re) {
                                         if (re) {
                                             fprintf(stderr, "[vz] resume failed: %s\n",
                                                     re.localizedDescription.UTF8String);
                                             exit(1);
                                         }
                                         fprintf(stderr, "[vz] restored+resumed in %.0f ms ram=%lluMB cpus=%d\n",
                                                 (CFAbsoluteTimeGetCurrent() - t0) * 1000.0, ramMB, cpus);
                                     }];
                                 }];
                });
            } else {
                fprintf(stderr, "[vz] --restore requires macOS 14\n");
                return 1;
            }
        } else {
            dispatch_sync(g_q, ^{
                [vm startWithCompletionHandler:^(NSError *e) {
                    if (e) { fprintf(stderr, "[vz] start failed: %s\n", e.localizedDescription.UTF8String); exit(1); }
                    fprintf(stderr, "[vz] started ram=%lluMB cpus=%d\n", ramMB, cpus);
                }];
            });
        }
        [[NSRunLoop mainRunLoop] run];
        return 0;
    }
}
