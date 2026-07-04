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
// Usage: wandroid-vz <kernel> <initrd> <ram_mb> <cpus> <cmdline> [disk]
#import <Virtualization/Virtualization.h>
#import <Foundation/Foundation.h>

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

int main(int argc, const char **argv) {
    if (argc < 6) {
        fprintf(stderr, "usage: wandroid-vz kernel initrd ram_mb cpus cmdline [disk]\n");
        return 2;
    }
    @autoreleasepool {
        NSString *kernel = [NSString stringWithUTF8String:argv[1]];
        NSString *initrd = [NSString stringWithUTF8String:argv[2]];
        uint64_t ramMB = strtoull(argv[3], NULL, 10);
        int cpus = atoi(argv[4]);
        NSString *cmdline = [NSString stringWithUTF8String:argv[5]];

        VZVirtualMachineConfiguration *cfg = [[VZVirtualMachineConfiguration alloc] init];
        cfg.CPUCount = cpus > 0 ? cpus : 2;
        cfg.memorySize = ramMB * 1024ULL * 1024ULL;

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
        cfg.networkDevices = @[net];

        VZVirtioEntropyDeviceConfiguration *rng = [[VZVirtioEntropyDeviceConfiguration alloc] init];
        cfg.entropyDevices = @[rng];
        VZVirtioTraditionalMemoryBalloonDeviceConfiguration *balloon = [[VZVirtioTraditionalMemoryBalloonDeviceConfiguration alloc] init];
        cfg.memoryBalloonDevices = @[balloon];

        if (argc >= 7 && strlen(argv[6]) > 0) {
            NSError *de = nil;
            VZDiskImageStorageDeviceAttachment *da = [[VZDiskImageStorageDeviceAttachment alloc]
                initWithURL:[NSURL fileURLWithPath:[NSString stringWithUTF8String:argv[6]]] readOnly:NO error:&de];
            if (da) cfg.storageDevices = @[[[VZVirtioBlockDeviceConfiguration alloc] initWithAttachment:da]];
            else fprintf(stderr, "[vz] disk attach failed: %s\n", de.localizedDescription.UTF8String);
        }

        VZVirtioSocketDeviceConfiguration *vsock = [[VZVirtioSocketDeviceConfiguration alloc] init];
        cfg.socketDevices = @[vsock];

        NSError *err = nil;
        if (![cfg validateWithError:&err]) {
            fprintf(stderr, "[vz] invalid config: %s\n", err.localizedDescription.UTF8String);
            return 1;
        }

        dispatch_queue_t q = dispatch_queue_create("vz", DISPATCH_QUEUE_SERIAL);
        VZVirtualMachine *vm = [[VZVirtualMachine alloc] initWithConfiguration:cfg queue:q];
        Delegate *del = [[Delegate alloc] init];
        dispatch_sync(q, ^{ vm.delegate = del; });
        dispatch_sync(q, ^{
            [vm startWithCompletionHandler:^(NSError *e) {
                if (e) { fprintf(stderr, "[vz] start failed: %s\n", e.localizedDescription.UTF8String); exit(1); }
                fprintf(stderr, "[vz] started ram=%lluMB cpus=%d\n", ramMB, cpus);
            }];
        });
        [[NSRunLoop mainRunLoop] run];
        return 0;
    }
}
