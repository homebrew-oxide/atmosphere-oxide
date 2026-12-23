// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The names and priorities of the threads in the system modules of Atmosphere.

use super::ThreadOptions;

/// A thread of a system module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "SystemThreadDefinition")]
pub struct SystemThread {
    #[doc(alias = "AMS_GET_SYSTEM_THREAD_NAME")]
    pub name: &'static str,
    #[doc(alias = "AMS_GET_SYSTEM_THREAD_PRIORITY")]
    pub priority: i32,
}

impl SystemThread {
    /// Returns the options to start the thread on the default core of the process.
    pub const fn options(self) -> ThreadOptions<'static> {
        ThreadOptions::new(self.name, self.priority)
    }
}

macro_rules! threads {
    ($($constant:ident = $priority:literal, $name:literal;)+) => {$(
        pub const $constant: SystemThread = SystemThread {
            name: $name,
            priority: $priority,
        };
    )+};
}

threads! {
    SM_MAIN = -1, "ams.sm.Main";
    SM_DISPATCHER_THREAD = -1, "ams.sm.DispatcherThread";

    SPL_MAIN = -1, "ams.spl.Main";

    LDR_MAIN = 21, "ams.ldr.Main";

    PM_MAIN = 21, "ams.pm.Main";
    PM_PROCESS_TRACK = 21, "ams.pm.ProcessTrack";

    NCM_MAIN_WAIT_THREADS = 21, "ams.ncm.MainWaitThreads";
    NCM_CONTENT_MANAGER_SERVER_IPC_SESSION = 21, "ams.ncm.ContentManagerServerIpcSession";
    NCM_LOCATION_RESOLVER_SERVER_IPC_SESSION = 21, "ams.ncm.LocationResolverServerIpcSession";

    SDMMC_DEVICE_DETECTOR = 11, "ams.sdmmc.DeviceDetector";

    FS_WORKER_THREAD_POOL = 16, "ams.fs.WorkerThreadPool";
    FS_MAIN = 17, "ams.fs.Main";
    FS_WORKER_REAL_TIME_ACCESS = 17, "ams.fs.WorkerRealTimeAccess";
    FS_WORKER_NORMAL_PRIORITY_ACCESS = 18, "ams.fs.WorkerNormalPriorityAccess";
    FS_WORKER_LOW_PRIORITY_ACCESS = 19, "ams.fs.WorkerLowPriorityAccess";
    FS_WORKER_BACKGROUND_ACCESS = 30, "ams.fs.WorkerBackgroundAccess";
    FS_PATROL_READER = 30, "ams.fs.PatrolReader";

    BOOT_MAIN = -1, "ams.boot.Main";

    MITM_INITIALIZE_THREAD = -7, "ams.mitm.InitializeThread";

    MITM_SF_QUERY_SERVER_PROCESS_THREAD = -1, "ams.mitm_sf.QueryServerProcessThread";

    MITM_FS_ROM_FILE_SYSTEM_INITIALIZE_THREAD = 16, "ams.mitm_fs.RomFileSystemInitializeThread";
    MITM_FS_ROM_FILE_SYSTEM_FINALIZE_THREAD = 16, "ams.mitm_fs.RomFileSystemFinalizeThread";

    MITM_DEBUG_THROW_THREAD = 21, "ams.mitm.DebugThrowThread";

    MITM_SYSUPDATER_IPC_SERVER = 21, "ams.mitm_sysupdater.IpcServer";
    MITM_SYSUPDATER_ASYNC_PREPARE_SD_CARD_UPDATE_TASK = 21,
        "ams.mitm_sysupdater.AsyncPrepareSdCardUpdateTask";

    BOOT2_MAIN = 20, "ams.boot2.Main";

    LOG_MANAGER_MAIN_THREAD = 10, "ams.LogManager.MainThread";

    LM_IPC_SERVER = 10, "ams.lm.IpcServer";
    LM_FLUSH = 10, "ams.lm.Flush";
    LM_HTCS_CONNECTION = 10, "ams.lm.HtcsConnection";

    DMNT_MULTI_CORE_EVENT_MANAGER = -3, "ams.dmnt.MultiCoreEventManager";
    DMNT_CHEAT_DEBUG_EVENTS = -1, "ams.dmnt.CheatDebugEvents";
    DMNT_MULTI_CORE_BP = -1, "ams.dmnt.MultiCoreBP";
    DMNT_MAIN = 11, "ams.dmnt.Main";
    DMNT_IPC = 11, "ams.dmnt.Ipc";
    DMNT_CHEAT_DETECT = 11, "ams.dmnt.CheatDetect";
    DMNT_CHEAT_VIRTUAL_MACHINE = 20, "ams.dmnt.CheatVirtualMachine";

    FATAL_MAIN = -13, "ams.fatal.Main";

    FATALSRV_FATAL_TASK_THREAD = -13, "ams.fatalsrv.FatalTaskThread";
    FATALSRV_IPC_DISPATCHER = 9, "ams.fatalsrv.IpcDispatcher";

    CREPORT_MAIN = 16, "ams.creport.Main";

    RO_MAIN = 21, "ams.ro.Main";

    GPIO_INTERRUPT_HANDLER = -12, "ams.gpio.InterruptHandler";

    BPC_IPC_SERVER = 4, "ams.bpc.IpcServer";

    POWCTL_INTERRUPT_HANDLER = 9, "ams.powctl.InterruptHandler";

    HID_IPC_SERVER = -10, "ams.hid.IpcServer";

    NS_APPLICATION_MANAGER_IPC_SESSION = 21, "ams.ns.ApplicationManagerIpcSession";

    NSSRV_ASYNC_PREPARE_CARD_UPDATE_TASK = 21, "ams.nssrv.AsyncPrepareCardUpdateTask";

    SETTINGS_MAIN = 21, "ams.settings.Main";
    SETTINGS_IPC_SERVER = 21, "ams.settings.IpcServer";
    SETTINGS_LAZY_WRITER = 21, "ams.settings.LazyWriter";

    ERPT_MAIN = 21, "ams.erpt.Main";
    ERPT_IPC_SERVER = 21, "ams.erpt.IpcServer";

    SOCKET_RESOLVER_IPC_SERVER = 29, "ams.socket.ResolverIpcServer";

    JPEGDEC_MAIN = 21, "ams.jpegdec.Main";

    PGL_MAIN = 21, "ams.pgl.Main";
    PGL_PROCESS_CONTROL_TASK = 21, "ams.pgl.ProcessControlTask";

    HTC_MAIN = 10, "ams.htc.Main";
    HTC_HTC_IPC = 10, "ams.htc.HtcIpc";
    HTC_HTCS_IPC = 10, "ams.htc.HtcsIpc";
    HTC_HTCS_MONITOR = 10, "ams.htc.HtcsMonitor";
    HTC_HTCFS_IPC = 10, "ams.htc.HtcfsIpc";
    HTC_HTCFS_MONITOR = 10, "ams.htc.HtcfsMonitor";
    HTC_HTCLOW_DISCOVERY = 10, "ams.htc.HtclowDiscovery";
    HTC_HTCLOW_TCP_SERVER = 10, "ams.htc.HtclowTcpServer";
    HTC_HTCLOW_USB_INDICATION = 10, "ams.htc.HtclowUsbIndication";
    HTC_HTCLOW_LISTEN = 10, "ams.htc.HtclowListen";
    HTC_HTCLOW_OBSERVER = 10, "ams.htc.HtclowObserver";
    HTC_HTCLOW_SEND = 10, "ams.htc.HtclowSend";
    HTC_HTCLOW_RECEIVE = 10, "ams.htc.HtclowReceive";
    HTC_HTCMISC = 10, "ams.htc.Htcmisc";
    HTC_HTCMISC_RECEIVE = 10, "ams.htc.HtcmiscReceive";
    HTC_HTCMISC_SEND = 10, "ams.htc.HtcmiscSend";
    HTC_HTC_OBSERVER = 10, "ams.htc.HtcObserver";

    TMA_BRIDGE_PCIE_DRIVER = 10, "ams.tma.BridgePcieDriver";

    CS_MAIN = 20, "ams.cs.Main";
    CS_HIDCTL_SERVICE = 20, "ams.cs.HidctlService";
    CS_HIDCTL_LEGACY_SERVER = 20, "ams.cs.HidctlLegacyServer";
    CS_AUDIO_SERVER = 20, "ams.cs.AudioServer";
    CS_GRC_VIDEO_SENDER = 10, "ams.cs.GrcVideoSender";
    CS_GRC_VIDEO_READER = 10, "ams.cs.GrcVideoReader";
    CS_GRC_AUDIO_SENDER = 10, "ams.cs.GrcAudioSender";
    CS_GRC_AUDIO_READER = 10, "ams.cs.GrcAudioReader";

    SCS_SHELL_SERVER = 21, "ams.scs.ShellServer";
    SCS_SHELL_EVENT_HANDLER = 21, "ams.scs.ShellEventHandler";

    TIO_SERVER_MAIN = 21, "ams.TioServer.Main";
    TIO_SERVER_FILE_SERVER_HTCS_SERVER = 21, "ams.TioServer.FileServerHtcsServer";
    TIO_SERVER_SD_CARD_OBSERVER = 21, "ams.TioServer.SdCardObserver";

    MEMLET_MAIN = 16, "ams.memlet.Main";

    SPROFILE_IPC_SERVER = -1, "ams.sprofile.IpcServer";
}
