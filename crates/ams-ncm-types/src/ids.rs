// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

macro_rules! ids {
    ($(
        $(#[$meta:meta])*
        pub struct $name:ident $(: $($general:ident),+)? {
            $($(#[$value_meta:meta])* $value:ident = $number:expr;)*
        }
    )+) => {$(
        $(#[$meta])*
        #[derive(
            Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable,
        )]
        #[repr(transparent)]
        pub struct $name(pub u64);

        impl $name {
            $($(#[$value_meta])* pub const $value: Self = Self($number);)*
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{:016x}", self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({:016x})"), self.0)
            }
        }

        $($(
            impl From<$name> for $general {
                fn from(id: $name) -> Self {
                    Self(id.0)
                }
            }
        )+)?

        values!($name);
    )+};
}

ids! {
    /// A program, or whatever else a process can run.
    pub struct ProgramId {
        #[doc(alias = "InvalidProgramId")]
        INVALID = 0;
    }

    /// Data that is not a program.
    pub struct DataId {
        #[doc(alias = "InvalidDataId")]
        INVALID = 0;
    }

    /// A game or another program that the user starts.
    pub struct ApplicationId: ProgramId {
        #[doc(alias = "InvalidApplicationId")]
        INVALID = 0;
        START = 0x0100_0000_0001_0000;
        END = 0x01FF_FFFF_FFFF_FFFF;
    }

    pub struct ApplicationGroupId {}

    /// An update of an application.
    pub struct PatchId: ProgramId {}

    pub struct PatchGroupId {}

    pub struct AddOnContentId: DataId {}

    /// The difference between two versions of an application.
    pub struct DeltaId: ProgramId {}

    pub struct DataPatchId: DataId {}

    /// A program that is a part of the system.
    pub struct SystemProgramId: ProgramId {
        START = 0x0100_0000_0000_0000;
        FS = 0x0100_0000_0000_0000;
        LOADER = 0x0100_0000_0000_0001;
        NCM = 0x0100_0000_0000_0002;
        PM = 0x0100_0000_0000_0003;
        SM = 0x0100_0000_0000_0004;
        BOOT = 0x0100_0000_0000_0005;
        USB = 0x0100_0000_0000_0006;
        TMA = 0x0100_0000_0000_0007;
        BOOT2 = 0x0100_0000_0000_0008;
        SETTINGS = 0x0100_0000_0000_0009;
        BUS = 0x0100_0000_0000_000A;
        BLUETOOTH = 0x0100_0000_0000_000B;
        BCAT = 0x0100_0000_0000_000C;
        DMNT = 0x0100_0000_0000_000D;
        FRIENDS = 0x0100_0000_0000_000E;
        NIFM = 0x0100_0000_0000_000F;
        PTM = 0x0100_0000_0000_0010;
        SHELL = 0x0100_0000_0000_0011;
        BSD_SOCKETS = 0x0100_0000_0000_0012;
        HID = 0x0100_0000_0000_0013;
        AUDIO = 0x0100_0000_0000_0014;
        LOG_MANAGER = 0x0100_0000_0000_0015;
        WLAN = 0x0100_0000_0000_0016;
        CS = 0x0100_0000_0000_0017;
        LDN = 0x0100_0000_0000_0018;
        NV_SERVICES = 0x0100_0000_0000_0019;
        PCV = 0x0100_0000_0000_001A;
        PPC = 0x0100_0000_0000_001B;
        NVN_FLINGER = 0x0100_0000_0000_001C;
        PCIE = 0x0100_0000_0000_001D;
        ACCOUNT = 0x0100_0000_0000_001E;
        NS = 0x0100_0000_0000_001F;
        NFC = 0x0100_0000_0000_0020;
        PSC = 0x0100_0000_0000_0021;
        CAP_SRV = 0x0100_0000_0000_0022;
        AM = 0x0100_0000_0000_0023;
        SSL = 0x0100_0000_0000_0024;
        NIM = 0x0100_0000_0000_0025;
        CEC = 0x0100_0000_0000_0026;
        TSPM = 0x0100_0000_0000_0027;
        SPL = 0x0100_0000_0000_0028;
        LBL = 0x0100_0000_0000_0029;
        BTM = 0x0100_0000_0000_002A;
        ERPT = 0x0100_0000_0000_002B;
        TIME = 0x0100_0000_0000_002C;
        VI = 0x0100_0000_0000_002D;
        PCTL = 0x0100_0000_0000_002E;
        NPNS = 0x0100_0000_0000_002F;
        EUPLD = 0x0100_0000_0000_0030;
        ARP = 0x0100_0000_0000_0031;
        GLUE = 0x0100_0000_0000_0031;
        ECLCT = 0x0100_0000_0000_0032;
        ES = 0x0100_0000_0000_0033;
        FATAL = 0x0100_0000_0000_0034;
        GRC = 0x0100_0000_0000_0035;
        CREPORT = 0x0100_0000_0000_0036;
        RO = 0x0100_0000_0000_0037;
        PROFILER = 0x0100_0000_0000_0038;
        SDB = 0x0100_0000_0000_0039;
        MIGRATION = 0x0100_0000_0000_003A;
        JIT = 0x0100_0000_0000_003B;
        JPEG_DEC = 0x0100_0000_0000_003C;
        SAFE_MODE = 0x0100_0000_0000_003D;
        OLSC = 0x0100_0000_0000_003E;
        DT = 0x0100_0000_0000_003F;
        ND = 0x0100_0000_0000_0040;
        NGCT = 0x0100_0000_0000_0041;
        PGL = 0x0100_0000_0000_0042;
        OMM = 0x0100_0000_0000_0045;
        ETH = 0x0100_0000_0000_0046;
        NGC = 0x0100_0000_0000_0050;
        END = 0x0100_0000_0000_07FF;
        BROWSER_CORE_DLL = 0x0100_0000_0000_085D;
        MANU = 0x0100_0000_0000_B14A;
        HTC = 0x0100_0000_0000_B240;
        DMNT_GEN2 = 0x0100_0000_0000_D609;
        DEV_SERVER = 0x0100_0000_0000_D623;
    }

    /// A program that only exists in Atmosphère.
    pub struct AtmosphereProgramId: ProgramId, SystemProgramId {
        MITM = 0x0100_4154_4D53_0000;
        ATMOSPHERE_LOG_MANAGER = 0x0100_0000_0000_0420;
        ATMOSPHERE_MEMLET = 0x0100_0000_0000_0421;
    }

    /// Data that is a part of the system.
    pub struct SystemDataId: DataId {
        START = 0x0100_0000_0000_0800;
        CERT_STORE = 0x0100_0000_0000_0800;
        ERROR_MESSAGE = 0x0100_0000_0000_0801;
        MII_MODEL = 0x0100_0000_0000_0802;
        BROWSER_DLL = 0x0100_0000_0000_0803;
        HELP = 0x0100_0000_0000_0804;
        SHARED_FONT = 0x0100_0000_0000_0805;
        NG_WORD = 0x0100_0000_0000_0806;
        SSID_LIST = 0x0100_0000_0000_0807;
        DICTIONARY = 0x0100_0000_0000_0808;
        SYSTEM_VERSION = 0x0100_0000_0000_0809;
        AVATAR_IMAGE = 0x0100_0000_0000_080A;
        LOCAL_NEWS = 0x0100_0000_0000_080B;
        EULA = 0x0100_0000_0000_080C;
        URL_BLACK_LIST = 0x0100_0000_0000_080D;
        TIME_ZONE_BINAR = 0x0100_0000_0000_080E;
        CERT_STORE_CRUISER = 0x0100_0000_0000_080F;
        FONT_NINTENDO_EXTENSION = 0x0100_0000_0000_0810;
        FONT_STANDARD = 0x0100_0000_0000_0811;
        FONT_KOREAN = 0x0100_0000_0000_0812;
        FONT_CHINESE_TRADITIONAL = 0x0100_0000_0000_0813;
        FONT_CHINESE_SIMPLE = 0x0100_0000_0000_0814;
        FONT_BFCPX = 0x0100_0000_0000_0815;
        SYSTEM_UPDATE = 0x0100_0000_0000_0816;
        FIRMWARE_DEBUG_SETTINGS = 0x0100_0000_0000_0818;
        BOOT_IMAGE_PACKAGE = 0x0100_0000_0000_0819;
        BOOT_IMAGE_PACKAGE_SAFE = 0x0100_0000_0000_081A;
        BOOT_IMAGE_PACKAGE_EX_FAT = 0x0100_0000_0000_081B;
        BOOT_IMAGE_PACKAGE_EX_FAT_SAFE = 0x0100_0000_0000_081C;
        FATAL_MESSAGE = 0x0100_0000_0000_081D;
        CONTROLLER_ICON = 0x0100_0000_0000_081E;
        PLATFORM_CONFIG_ICOSA = 0x0100_0000_0000_081F;
        PLATFORM_CONFIG_COPPER = 0x0100_0000_0000_0820;
        PLATFORM_CONFIG_HOAG = 0x0100_0000_0000_0821;
        CONTROLLER_FIRMWARE = 0x0100_0000_0000_0822;
        NG_WORD2 = 0x0100_0000_0000_0823;
        PLATFORM_CONFIG_ICOSA_MARIKO = 0x0100_0000_0000_0824;
        APPLICATION_BLACK_LIST = 0x0100_0000_0000_0825;
        REBOOTLESS_SYSTEM_UPDATE_VERSION = 0x0100_0000_0000_0826;
        CONTENT_ACTION_TABLE = 0x0100_0000_0000_0827;
        PLATFORM_CONFIG_CALCIO = 0x0100_0000_0000_0829;
        PLATFORM_CONFIG_AULA = 0x0100_0000_0000_0831;
        END = 0x0100_0000_0000_0FFF;
    }

    pub struct SystemUpdateId: DataId {}

    /// A program with a graphical interface that is a part of the system.
    pub struct SystemAppletId: ProgramId {
        START = 0x0100_0000_0000_1000;
        QLAUNCH = 0x0100_0000_0000_1000;
        AUTH = 0x0100_0000_0000_1001;
        CABINET = 0x0100_0000_0000_1002;
        CONTROLLER = 0x0100_0000_0000_1003;
        DATA_ERASE = 0x0100_0000_0000_1004;
        ERROR = 0x0100_0000_0000_1005;
        NET_CONNECT = 0x0100_0000_0000_1006;
        PLAYER_SELECT = 0x0100_0000_0000_1007;
        SWKBD = 0x0100_0000_0000_1008;
        MII_EDIT = 0x0100_0000_0000_1009;
        WEB = 0x0100_0000_0000_100A;
        SHOP = 0x0100_0000_0000_100B;
        OVERLAY_DISP = 0x0100_0000_0000_100C;
        PHOTO_VIEWER = 0x0100_0000_0000_100D;
        SET = 0x0100_0000_0000_100E;
        OFFLINE_WEB = 0x0100_0000_0000_100F;
        LOGIN_SHARE = 0x0100_0000_0000_1010;
        WIFI_WEB_AUTH = 0x0100_0000_0000_1011;
        STARTER = 0x0100_0000_0000_1012;
        MY_PAGE = 0x0100_0000_0000_1013;
        PLAY_REPORT = 0x0100_0000_0000_1014;
        MAINTENANCE_MENU = 0x0100_0000_0000_1015;
        GIFT = 0x0100_0000_0000_101A;
        DUMMY_SHOP = 0x0100_0000_0000_101B;
        USER_MIGRATION = 0x0100_0000_0000_101C;
        ENCOUNTER = 0x0100_0000_0000_101D;
        STORY = 0x0100_0000_0000_1020;
        SYSTEM_WEB = 0x0100_0000_0000_1042;
        OPEN_WEB = 0x0100_0000_0000_1043;
        SPLAY = 0x0100_0000_0000_1048;
        END = 0x0100_0000_0000_1FFF;
    }

    pub struct SystemDebugAppletId: ProgramId {
        START = 0x0100_0000_0000_2000;
        SNAP_SHOT_DUMPER = 0x0100_0000_0000_2071;
        END = 0x0100_0000_0000_2FFF;
    }

    /// An applet that other programs start for a task, such as entering text.
    pub struct LibraryAppletId: ProgramId, SystemAppletId {
        AUTH = SystemAppletId::AUTH.0;
        CONTROLLER = SystemAppletId::CONTROLLER.0;
        ERROR = SystemAppletId::ERROR.0;
        PLAYER_SELECT = SystemAppletId::PLAYER_SELECT.0;
        SWKBD = SystemAppletId::SWKBD.0;
        WEB = SystemAppletId::WEB.0;
        SHOP = SystemAppletId::SHOP.0;
        PHOTO_VIEWER = SystemAppletId::PHOTO_VIEWER.0;
        OFFLINE_WEB = SystemAppletId::OFFLINE_WEB.0;
        LOGIN_SHARE = SystemAppletId::LOGIN_SHARE.0;
        WIFI_WEB_AUTH = SystemAppletId::WIFI_WEB_AUTH.0;
        MY_PAGE = SystemAppletId::MY_PAGE.0;
        SYSTEM_WEB = SystemAppletId::SYSTEM_WEB.0;
        OPEN_WEB = SystemAppletId::OPEN_WEB.0;
        SPLAY = SystemAppletId::SPLAY.0;
    }

    /// An applet that shows web pages.
    pub struct WebAppletId: ProgramId, SystemAppletId, LibraryAppletId {
        WEB = LibraryAppletId::WEB.0;
        SHOP = LibraryAppletId::SHOP.0;
        OFFLINE_WEB = LibraryAppletId::OFFLINE_WEB.0;
        LOGIN_SHARE = LibraryAppletId::LOGIN_SHARE.0;
        WIFI_WEB_AUTH = LibraryAppletId::WIFI_WEB_AUTH.0;
        SYSTEM_WEB = LibraryAppletId::SYSTEM_WEB.0;
        OPEN_WEB = LibraryAppletId::OPEN_WEB.0;
    }

    pub struct SystemApplicationId: ProgramId {}
}

const fn contains(ids: &[u64], id: u64) -> bool {
    let mut index = 0;
    while index < ids.len() {
        if ids[index] == id {
            return true;
        }
        index += 1;
    }
    false
}

impl ProgramId {
    #[doc(alias = "IsApplicationId")]
    pub const fn is_application(self) -> bool {
        ApplicationId::START.0 <= self.0 && self.0 <= ApplicationId::END.0
    }

    #[doc(alias = "IsAtmosphereProgramId")]
    pub const fn is_atmosphere_program(self) -> bool {
        const IDS: &[u64] = &[
            AtmosphereProgramId::MITM.0,
            AtmosphereProgramId::ATMOSPHERE_LOG_MANAGER.0,
            AtmosphereProgramId::ATMOSPHERE_MEMLET.0,
        ];
        contains(IDS, self.0)
    }

    #[doc(alias = "IsSystemProgramId")]
    pub const fn is_system_program(self) -> bool {
        (SystemProgramId::START.0 <= self.0 && self.0 <= SystemProgramId::END.0)
            || self.is_atmosphere_program()
    }

    #[doc(alias = "IsSystemAppletId")]
    pub const fn is_system_applet(self) -> bool {
        SystemAppletId::START.0 <= self.0 && self.0 <= SystemAppletId::END.0
    }

    #[doc(alias = "IsSystemDebugAppletId")]
    pub const fn is_system_debug_applet(self) -> bool {
        SystemDebugAppletId::START.0 <= self.0 && self.0 <= SystemDebugAppletId::END.0
    }

    #[doc(alias = "IsLibraryAppletId")]
    pub const fn is_library_applet(self) -> bool {
        const IDS: &[u64] = &[
            LibraryAppletId::AUTH.0,
            LibraryAppletId::CONTROLLER.0,
            LibraryAppletId::ERROR.0,
            LibraryAppletId::PLAYER_SELECT.0,
            LibraryAppletId::SWKBD.0,
            LibraryAppletId::WEB.0,
            LibraryAppletId::SHOP.0,
            LibraryAppletId::PHOTO_VIEWER.0,
            LibraryAppletId::OFFLINE_WEB.0,
            LibraryAppletId::LOGIN_SHARE.0,
            LibraryAppletId::WIFI_WEB_AUTH.0,
            LibraryAppletId::MY_PAGE.0,
            LibraryAppletId::SYSTEM_WEB.0,
            LibraryAppletId::OPEN_WEB.0,
            LibraryAppletId::SPLAY.0,
        ];
        contains(IDS, self.0)
    }

    #[doc(alias = "IsWebAppletId")]
    pub const fn is_web_applet(self) -> bool {
        const IDS: &[u64] = &[
            WebAppletId::WEB.0,
            WebAppletId::SHOP.0,
            WebAppletId::OFFLINE_WEB.0,
            WebAppletId::LOGIN_SHARE.0,
            WebAppletId::WIFI_WEB_AUTH.0,
            WebAppletId::SYSTEM_WEB.0,
            WebAppletId::OPEN_WEB.0,
        ];
        contains(IDS, self.0)
    }
}

impl DataId {
    #[doc(alias = "IsSystemDataId")]
    pub const fn is_system_data(self) -> bool {
        SystemDataId::START.0 <= self.0 && self.0 <= SystemDataId::END.0
    }
}
