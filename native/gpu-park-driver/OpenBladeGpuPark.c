/*
 * OpenBladeGpuPark.c - "parked GPU" driver (UMDF 2, x64), adapted from BladeEco and GPU Valet.
 * Copyright (c) 2026 GPU Valet and BladeEco Contributors (tech-braxton). MIT License: see LICENSE.txt in this folder.
 *
 * Bound to the NVIDIA GPU and the other functions of its card (audio, sometimes USB) in place of their
 * normal drivers. It never talks to the hardware: it only owns the power policy and lets them idle into
 * D3cold. Once all are there, Windows turns off the PCIe slot's power resource (on RZ09-0581
 * \_SB.PC00.RP11.PXP), which removes power from the GPU. Background: docs/gpu-park.md.
 */
#include <windows.h>
#include <initguid.h>
#include <devpropdef.h>
#include <devpkey.h>
#include <wdf.h>

#define IDLE_MS         2000        /* idle time before power-off */
#define SETTLE_MS       15000       /* wait after that before the extra cycle, see OpenBladeGpuParkWork */

/*
 * Shortly after a cold boot the GPU stays on for longer. If powering it back on ever hangs in the
 * firmware, the user has to force the laptop off; this window lets the restore task put the NVIDIA
 * driver back on the next boot while the GPU is still on, so that the same hang is not hit again.
 */
#define BOOT_WINDOW_MS  (5 * 60 * 1000)
#define BOOT_IDLE_MS    (2 * 60 * 1000)

/* Volatile device properties, read by the scripts and tests: {guid} 2 = NTSTATUS of the idle
 * settings, {guid} 3 = number of extra off/on cycles done. */
DEFINE_DEVPROPKEY(DEVPKEY_OpenBladeGpuPark_IdleStatus, 0xd2f4a7c1, 0x5b38, 0x4e96, 0xa1, 0x0d, 0x7c, 0x42, 0xe8, 0x19, 0x6f, 0xb5, 2);
DEFINE_DEVPROPKEY(DEVPKEY_OpenBladeGpuPark_CycleCount, 0xd2f4a7c1, 0x5b38, 0x4e96, 0xa1, 0x0d, 0x7c, 0x42, 0xe8, 0x19, 0x6f, 0xb5, 3);

typedef struct _PARK_CONTEXT {
    WDFTIMER      Timer;
    WDFWORKITEM   WorkItem;
    volatile LONG IdleMs;           /* idle timeout currently in force */
    BOOLEAN       CyclesSlot;       /* TRUE on PCI function 0 only: one function is enough */
    volatile LONG InCycle;
    volatile LONG WorkActive;
    ULONG         Cycles;
} PARK_CONTEXT;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(PARK_CONTEXT, ParkGetContext)

DRIVER_INITIALIZE DriverEntry;
EVT_WDF_DRIVER_DEVICE_ADD OpenBladeGpuParkDeviceAdd;
EVT_WDF_DEVICE_D0_ENTRY OpenBladeGpuParkD0Entry;
EVT_WDF_TIMER OpenBladeGpuParkTimer;
EVT_WDF_WORKITEM OpenBladeGpuParkWork;

static NTSTATUS SetIdle(_In_ WDFDEVICE Device, _In_ ULONG IdleMs)
{
    WDF_DEVICE_POWER_POLICY_IDLE_SETTINGS idle;

    WDF_DEVICE_POWER_POLICY_IDLE_SETTINGS_INIT(&idle, IdleCannotWakeFromS0);   /* never arm wake */
    idle.DxState                       = PowerDeviceD3;
    idle.IdleTimeout                   = IdleMs;
    idle.Enabled                       = WdfTrue;
    idle.UserControlOfIdleSettings     = IdleDoNotAllowUserControl;
    idle.ExcludeD3Cold                 = WdfFalse;  /* allow full power-off */
    /* The BIOS powers the GPU on during resume. The default leaves Windows believing it is still off. */
    idle.PowerUpIdleDeviceOnSystemWake = WdfTrue;
    return WdfDeviceAssignS0IdleSettings(Device, &idle);
}

static void SetProperty(_In_ WDFDEVICE Device, _In_ const DEVPROPKEY *Key, _In_ ULONG Value)
{
    WDF_DEVICE_PROPERTY_DATA data;

    WDF_DEVICE_PROPERTY_DATA_INIT(&data, Key);
    (void)WdfDeviceAssignProperty(Device, &data, DEVPROP_TYPE_UINT32, sizeof(Value), &Value);
}

/* PCI: device number in the high word, function in the low word. If unknown, cycle: it is harmless. */
static BOOLEAN IsFunctionZero(_In_ WDFDEVICE Device)
{
    WDF_DEVICE_PROPERTY_DATA data;
    DEVPROPTYPE type;
    ULONG address = 0, needed = 0;

    WDF_DEVICE_PROPERTY_DATA_INIT(&data, &DEVPKEY_Device_Address);
    if (!NT_SUCCESS(WdfDeviceQueryPropertyEx(Device, &data, sizeof(address), &address, &needed, &type))) {
        return TRUE;
    }
    return (address & 0xFFFF) == 0;
}

NTSTATUS DriverEntry(_In_ PDRIVER_OBJECT DriverObject, _In_ PUNICODE_STRING RegistryPath)
{
    WDF_DRIVER_CONFIG config;

    WDF_DRIVER_CONFIG_INIT(&config, OpenBladeGpuParkDeviceAdd);
    return WdfDriverCreate(DriverObject, RegistryPath, WDF_NO_OBJECT_ATTRIBUTES, &config, WDF_NO_HANDLE);
}

NTSTATUS OpenBladeGpuParkDeviceAdd(_In_ WDFDRIVER Driver, _Inout_ PWDFDEVICE_INIT DeviceInit)
{
    WDF_PNPPOWER_EVENT_CALLBACKS power;
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_TIMER_CONFIG timerConfig;
    WDF_WORKITEM_CONFIG workConfig;
    PARK_CONTEXT *context;
    WDFDEVICE device;
    NTSTATUS status;

    UNREFERENCED_PARAMETER(Driver);

    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&power);
    power.EvtDeviceD0Entry = OpenBladeGpuParkD0Entry;
    WdfDeviceInitSetPnpPowerEventCallbacks(DeviceInit, &power);

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, PARK_CONTEXT);
    status = WdfDeviceCreate(&DeviceInit, &attributes, &device);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    context = ParkGetContext(device);
    context->IdleMs = (GetTickCount64() < BOOT_WINDOW_MS) ? BOOT_IDLE_MS : IDLE_MS;
    context->CyclesSlot = IsFunctionZero(device);

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = device;
    WDF_TIMER_CONFIG_INIT(&timerConfig, OpenBladeGpuParkTimer);
    timerConfig.AutomaticSerialization = FALSE;
    status = WdfTimerCreate(&timerConfig, &attributes, &context->Timer);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    WDF_WORKITEM_CONFIG_INIT(&workConfig, OpenBladeGpuParkWork);
    workConfig.AutomaticSerialization = FALSE;
    status = WdfWorkItemCreate(&workConfig, &attributes, &context->WorkItem);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    /* Microsoft: do not fail device start on an error here. The device then just stays on, and the
     * scripts report the status. */
    SetProperty(device, &DEVPKEY_OpenBladeGpuPark_IdleStatus, (ULONG)SetIdle(device, context->IdleMs));
    SetProperty(device, &DEVPKEY_OpenBladeGpuPark_CycleCount, 0);
    return STATUS_SUCCESS;
}

NTSTATUS OpenBladeGpuParkD0Entry(_In_ WDFDEVICE Device, _In_ WDF_POWER_DEVICE_STATE PreviousState)
{
    PARK_CONTEXT *context = ParkGetContext(Device);

    UNREFERENCED_PARAMETER(PreviousState);

    /* Started, or woken by the system rather than by OpenBladeGpuParkWork: do the extra cycle later. */
    if (InterlockedCompareExchange(&context->InCycle, 0, 0) == 0) {
        (void)WdfTimerStart(context->Timer,
            WDF_REL_TIMEOUT_IN_MS(InterlockedCompareExchange(&context->IdleMs, 0, 0) + SETTLE_MS));
    }
    return STATUS_SUCCESS;
}

void OpenBladeGpuParkTimer(_In_ WDFTIMER Timer)
{
    WdfWorkItemEnqueue(ParkGetContext(WdfTimerGetParentObject(Timer))->WorkItem);
}

/*
 * After hibernate or Fast Startup the firmware ignores the first power-off: PXP._OFF only clears its
 * S4DT flag. Windows does not retry, so bring the GPU back once and let it idle again. This also runs
 * after the first start, because the flag may be left over from before the GPU was parked.
 */
void OpenBladeGpuParkWork(_In_ WDFWORKITEM WorkItem)
{
    WDFDEVICE device = (WDFDEVICE)WdfWorkItemGetParentObject(WorkItem);
    PARK_CONTEXT *context = ParkGetContext(device);
    ULONGLONG start;
    NTSTATUS status;

    /* Windows can start this again while it still runs. Two at once would overlap their StopIdle calls and
     * the cycle counter, so try again later. D0Entry must not wait for this: StopIdle waits for D0Entry. */
    if (InterlockedCompareExchange(&context->WorkActive, 1, 0) != 0) {
        (void)WdfTimerStart(context->Timer, WDF_REL_TIMEOUT_IN_MS(IDLE_MS + SETTLE_MS));
        return;
    }

    if (context->IdleMs != IDLE_MS) {               /* the boot window is over */
        status = SetIdle(device, IDLE_MS);
        if (NT_SUCCESS(status)) {
            InterlockedExchange(&context->IdleMs, IDLE_MS);
        }
        SetProperty(device, &DEVPKEY_OpenBladeGpuPark_IdleStatus, (ULONG)status);
    }
    if (!context->CyclesSlot) {
        goto done;
    }

    start = GetTickCount64();
    InterlockedExchange(&context->InCycle, 1);
    status = WdfDeviceStopIdle(device, TRUE);       /* returns once the device is in D0 */
    InterlockedExchange(&context->InCycle, 0);
    if (!NT_SUCCESS(status)) {
        goto done;
    }
    WdfDeviceResumeIdle(device);
    SetProperty(device, &DEVPKEY_OpenBladeGpuPark_CycleCount, ++context->Cycles);

    /* A long wait means the PC slept in between, and D0Entry took that wake for our own. Go again. */
    if (GetTickCount64() - start > 10000) {
        (void)WdfTimerStart(context->Timer, WDF_REL_TIMEOUT_IN_MS(IDLE_MS + SETTLE_MS));
    }

done:
    InterlockedExchange(&context->WorkActive, 0);
}
