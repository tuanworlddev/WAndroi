// Minimal Virtualization.framework Linux microVM launcher.
// Proves: VZ boots a real Linux kernel on Apple Silicon with only the
// com.apple.security.virtualization entitlement (no root). Prints guest
// console to stdout and its own physical footprint after N seconds.
//
// Usage: vzboot <vmlinuz> <initramfs> <ram_mb> <seconds>
#import <Virtualization/Virtualization.h>
#import <Foundation/Foundation.h>
#import <mach/mach.h>

static uint64_t footprint_mb(void) {
    task_vm_info_data_t info;
    mach_msg_type_number_t count = TASK_VM_INFO_COUNT;
    if (task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &count) == KERN_SUCCESS)
        return info.phys_footprint / (1024 * 1024);
    return 0;
}

int main(int argc, const char **argv) {
    if (argc < 5) { fprintf(stderr, "usage: vzboot vmlinuz initramfs ram_mb seconds\n"); return 2; }
    @autoreleasepool {
        NSString *kernel = [NSString stringWithUTF8String:argv[1]];
        NSString *initrd = [NSString stringWithUTF8String:argv[2]];
        uint64_t ramMB = strtoull(argv[3], NULL, 10);
        int seconds = atoi(argv[4]);

        fprintf(stderr, "[vzboot] VZ min mem=%llu MB max=%llu MB hv_support present\n",
            VZVirtualMachineConfiguration.minimumAllowedMemorySize/(1024*1024),
            VZVirtualMachineConfiguration.maximumAllowedMemorySize/(1024*1024));
        VZVirtualMachineConfiguration *cfg = [[VZVirtualMachineConfiguration alloc] init];
        cfg.CPUCount = 2;
        cfg.memorySize = ramMB * 1024ULL * 1024ULL;

        VZLinuxBootLoader *boot = [[VZLinuxBootLoader alloc] initWithKernelURL:[NSURL fileURLWithPath:kernel]];
        boot.initialRamdiskURL = [NSURL fileURLWithPath:initrd];
        boot.commandLine = @"console=hvc0 quiet";
        cfg.bootLoader = boot;

        // Serial console -> our stdout, so we can see the guest actually boot.
        VZVirtioConsoleDeviceSerialPortConfiguration *serial = [[VZVirtioConsoleDeviceSerialPortConfiguration alloc] init];
        VZFileHandleSerialPortAttachment *att = [[VZFileHandleSerialPortAttachment alloc]
            initWithFileHandleForReading:[NSFileHandle fileHandleWithStandardInput]
            fileHandleForWriting:[NSFileHandle fileHandleWithStandardOutput]];
        serial.attachment = att;
        cfg.serialPorts = @[serial];

        // A virtio-net NIC (NAT) — this is how the host reaches ADB-over-TCP later.
// net removed for prototype

        VZVirtioEntropyDeviceConfiguration *rng = [[VZVirtioEntropyDeviceConfiguration alloc] init];
        cfg.entropyDevices = @[rng];
        VZVirtioTraditionalMemoryBalloonDeviceConfiguration *balloon = [[VZVirtioTraditionalMemoryBalloonDeviceConfiguration alloc] init];
        cfg.memoryBalloonDevices = @[balloon];

        NSError *err = nil;
        if (![cfg validateWithError:&err]) {
            fprintf(stderr, "VZ config invalid: %s\n", err.localizedDescription.UTF8String);
            return 1;
        }

        dispatch_queue_t q = dispatch_queue_create("vm", DISPATCH_QUEUE_SERIAL);
        VZVirtualMachine *vm = [[VZVirtualMachine alloc] initWithConfiguration:cfg queue:q];

        __block bool started = false;
        dispatch_sync(q, ^{
            [vm startWithCompletionHandler:^(NSError *e) {
                if (e) { fprintf(stderr, "VZ start failed: %s\n", e.localizedDescription.UTF8String); }
                else { started = true; fprintf(stderr, "[vzboot] VM started (ram=%llu MB)\n", ramMB); }
            }];
        });

        // Let it boot, then sample this process's footprint (host cost of the VM).
        for (int i = 0; i < seconds; i++) {
            [NSThread sleepForTimeInterval:1.0];
            if (i == seconds - 1)
                fprintf(stderr, "[vzboot] footprint after %ds: %llu MB (started=%d)\n",
                        seconds, footprint_mb(), started);
        }
        fprintf(stderr, "[vzboot] FOOTPRINT_MB=%llu STARTED=%d\n", footprint_mb(), started);
        return started ? 0 : 1;
    }
}
