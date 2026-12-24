// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What reports can contain.

use core::fmt;

use ams_sf::values;
use bytemuck::{Pod, Zeroable};

use crate::FieldType;

/// A group of fields that one program submits together.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct CategoryId(pub u32);

/// A value in a report.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Pod, Zeroable)]
#[repr(transparent)]
pub struct FieldId(pub u32);

values!(CategoryId, FieldId);

/// What is known about a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldInfo {
    pub id: FieldId,
    /// The name of the field in reports.
    #[doc(alias = "FieldString")]
    pub name: &'static str,
    #[doc(alias = "ConvertFieldToCategory")]
    pub category: CategoryId,
    #[doc(alias = "ConvertFieldToType")]
    pub field_type: FieldType,
    /// Whether only the owner of the private key may read the value.
    #[doc(alias("ConvertFieldToFlag", "FieldFlag"))]
    pub is_encrypted: bool,
}

/// A [`FieldInfo`] in the table of all fields.
///
/// It is as small as possible, because there are a thousand of them. For the same reason it has no
/// pointer to the name, which the startup code would have to relocate.
struct PackedInfo {
    id: u16,
    category: u16,
    /// The place of the name in [`FIELD_NAMES`].
    name_start: u16,
    name_size: u8,
    field_type: FieldType,
    is_encrypted: bool,
}

impl PackedInfo {
    /// Packs a table at compile time. The names have to be one after the other in [`FIELD_NAMES`].
    const fn pack<const COUNT: usize>(infos: &[FieldInfo; COUNT]) -> [Self; COUNT] {
        let mut packed = [const {
            Self {
                id: 0,
                category: 0,
                name_start: 0,
                name_size: 0,
                field_type: FieldType::U64,
                is_encrypted: false,
            }
        }; COUNT];
        let mut name_start = 0;
        let mut index = 0;
        while index < COUNT {
            let info = &infos[index];
            let name_size = info.name.len();
            assert!(info.id.0 <= u16::MAX as u32 && info.category.0 <= u16::MAX as u32);
            assert!(name_start <= u16::MAX as usize && name_size <= u8::MAX as usize);
            packed[index] = Self {
                id: info.id.0 as u16,
                category: info.category.0 as u16,
                name_start: name_start as u16,
                name_size: name_size as u8,
                field_type: info.field_type,
                is_encrypted: info.is_encrypted,
            };
            name_start += name_size;
            index += 1;
        }
        packed
    }

    fn unpack(&self) -> FieldInfo {
        FieldInfo {
            id: FieldId(self.id.into()),
            name: &FIELD_NAMES[self.name_start.into()..][..self.name_size.into()],
            category: CategoryId(self.category.into()),
            field_type: self.field_type,
            is_encrypted: self.is_encrypted,
        }
    }
}

impl CategoryId {
    /// The number of categories.
    pub const COUNT: usize = CATEGORIES.len();

    /// Returns the position of the category in the order of the IDs.
    #[doc(alias("FindCategoryIndex", "IsValidCategory"))]
    pub fn index(self) -> Option<usize> {
        CATEGORIES.binary_search(&self).ok()
    }
}

impl FieldId {
    #[doc(alias = "FindFieldIndex")]
    pub fn info(self) -> Option<FieldInfo> {
        let id = u16::try_from(self.0).ok()?;
        let index = FIELDS.binary_search_by_key(&id, |field| field.id).ok()?;
        Some(FIELDS[index].unpack())
    }
}

impl fmt::Debug for CategoryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.index() {
            Some(index) => f.write_str(CATEGORY_NAMES[index]),
            None => write!(f, "CategoryId({})", self.0),
        }
    }
}

impl fmt::Debug for FieldId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.info() {
            Some(info) => f.write_str(info.name),
            None => write!(f, "FieldId({})", self.0),
        }
    }
}

macro_rules! categories {
    ($($name:ident = $id:literal, $text:literal;)+) => {
        impl CategoryId {
            $(pub const $name: Self = Self($id);)+
        }

        /// All categories, sorted by ID.
        static CATEGORIES: &[CategoryId] = &[$(CategoryId::$name,)+];
        /// The names of [`CATEGORIES`], which only debug output needs.
        static CATEGORY_NAMES: [&str; CATEGORIES.len()] = [$($text,)+];
    };
}

macro_rules! fields {
    ($(
        $name:ident = $id:literal, $text:literal, $category:ident, $type:ident $(, $flag:ident)?;
    )+) => {
        impl FieldId {
            $(pub const $name: Self = Self($id);)+
        }

        /// All fields, sorted by ID.
        static FIELDS: &[PackedInfo] = &PackedInfo::pack(&[$(FieldInfo {
            id: FieldId::$name,
            name: $text,
            category: CategoryId::$category,
            field_type: FieldType::$type,
            is_encrypted: fields!(@is_encrypted $($flag)?),
        },)+]);
        static FIELD_NAMES: &str = concat!($($text,)+);
    };
    (@is_encrypted) => { false };
    (@is_encrypted encrypted) => { true };
}

categories! {
    TEST = 0, "Test";
    ERROR_INFO = 1, "ErrorInfo";
    CONNECTION_STATUS_INFO = 2, "ConnectionStatusInfo";
    NETWORK_INFO = 3, "NetworkInfo";
    NX_MAC_ADDRESS_INFO = 4, "NXMacAddressInfo";
    STEALTH_NETWORK_INFO = 5, "StealthNetworkInfo";
    LIMIT_HIGH_CAPACITY_INFO = 6, "LimitHighCapacityInfo";
    NAT_TYPE_INFO = 7, "NATTypeInfo";
    WIRELESS_AP_MAC_ADDRESS_INFO = 8, "WirelessAPMacAddressInfo";
    GLOBAL_IP_ADDRESS_INFO = 9, "GlobalIPAddressInfo";
    ENABLE_WIRELESS_INTERFACE_INFO = 10, "EnableWirelessInterfaceInfo";
    ENABLE_WIFI_INFO = 11, "EnableWifiInfo";
    ENABLE_BLUETOOTH_INFO = 12, "EnableBluetoothInfo";
    ENABLE_NFC_INFO = 13, "EnableNFCInfo";
    NINTENDO_ZONE_SSID_LIST_VERSION_INFO = 14, "NintendoZoneSSIDListVersionInfo";
    LAN_ADAPTER_MAC_ADDRESS_INFO = 15, "LANAdapterMacAddressInfo";
    APPLICATION_INFO = 16, "ApplicationInfo";
    OCCURRENCE_INFO = 17, "OccurrenceInfo";
    PRODUCT_MODEL_INFO = 18, "ProductModelInfo";
    CURRENT_LANGUAGE_INFO = 19, "CurrentLanguageInfo";
    USE_NETWORK_TIME_PROTOCOL_INFO = 20, "UseNetworkTimeProtocolInfo";
    TIME_ZONE_INFO = 21, "TimeZoneInfo";
    CONTROLLER_FIRMWARE_INFO = 22, "ControllerFirmwareInfo";
    VIDEO_OUTPUT_INFO = 23, "VideoOutputInfo";
    NAND_FREE_SPACE_INFO = 24, "NANDFreeSpaceInfo";
    SD_CARD_FREE_SPACE_INFO = 25, "SDCardFreeSpaceInfo";
    SCREEN_BRIGHTNESS_INFO = 26, "ScreenBrightnessInfo";
    AUDIO_FORMAT_INFO = 27, "AudioFormatInfo";
    MUTE_ON_HEADSET_UNPLUGGED_INFO = 28, "MuteOnHeadsetUnpluggedInfo";
    NUM_USER_REGISTERED_INFO = 29, "NumUserRegisteredInfo";
    DATA_DELETION_INFO = 30, "DataDeletionInfo";
    CONTROLLER_VIBRATION_INFO = 31, "ControllerVibrationInfo";
    LOCK_SCREEN_INFO = 32, "LockScreenInfo";
    INTERNAL_BATTERY_LOT_NUMBER_INFO = 33, "InternalBatteryLotNumberInfo";
    LEFT_CONTROLLER_SERIAL_NUMBER_INFO = 34, "LeftControllerSerialNumberInfo";
    RIGHT_CONTROLLER_SERIAL_NUMBER_INFO = 35, "RightControllerSerialNumberInfo";
    NOTIFICATION_INFO = 36, "NotificationInfo";
    TV_INFO = 37, "TVInfo";
    SLEEP_INFO = 38, "SleepInfo";
    CONNECTION_INFO = 39, "ConnectionInfo";
    NETWORK_ERROR_INFO = 40, "NetworkErrorInfo";
    FILE_ACCESS_PATH_INFO = 41, "FileAccessPathInfo";
    GAME_CARD_CID_INFO = 42, "GameCardCIDInfo";
    NANDCID_INFO_DEPRECATED = 43, "NANDCIDInfoDeprecated";
    MICRO_SDCID_INFO_DEPRECATED = 44, "MicroSDCIDInfoDeprecated";
    NAND_SPEED_MODE_INFO = 45, "NANDSpeedModeInfo";
    MICRO_SD_SPEED_MODE_INFO = 46, "MicroSDSpeedModeInfo";
    GAME_CARD_SPEED_MODE_INFO = 47, "GameCardSpeedModeInfo";
    USER_ACCOUNT_INTERNAL_ID_INFO = 48, "UserAccountInternalIDInfo";
    NETWORK_SERVICE_ACCOUNT_INTERNAL_ID_INFO = 49, "NetworkServiceAccountInternalIDInfo";
    NINTENDO_ACCOUNT_INTERNAL_ID_INFO = 50, "NintendoAccountInternalIDInfo";
    USB3_AVAILABLE_INFO = 51, "USB3AvailableInfo";
    CALL_STACK_INFO = 52, "CallStackInfo";
    SYSTEM_STARTUP_LOG_INFO = 53, "SystemStartupLogInfo";
    REGION_SETTING_INFO = 54, "RegionSettingInfo";
    NINTENDO_ZONE_CONNECTED_INFO = 55, "NintendoZoneConnectedInfo";
    FORCE_SLEEP_INFO = 56, "ForceSleepInfo";
    CHARGER_INFO = 57, "ChargerInfo";
    RADIO_STRENGTH_INFO = 58, "RadioStrengthInfo";
    ERROR_INFO_AUTO = 59, "ErrorInfoAuto";
    ACCESS_POINT_INFO = 60, "AccessPointInfo";
    ERROR_INFO_DEFAULTS = 61, "ErrorInfoDefaults";
    SYSTEM_POWER_STATE_INFO = 62, "SystemPowerStateInfo";
    PERFORMANCE_INFO = 63, "PerformanceInfo";
    THROTTLING_INFO = 64, "ThrottlingInfo";
    GAME_CARD_ERROR_INFO = 65, "GameCardErrorInfo";
    EDID_INFO = 66, "EdidInfo";
    THERMAL_INFO = 67, "ThermalInfo";
    CRADLE_FIRMWARE_INFO = 68, "CradleFirmwareInfo";
    RUNNING_APPLICATION_INFO = 69, "RunningApplicationInfo";
    RUNNING_APPLET_INFO = 70, "RunningAppletInfo";
    FOCUSED_APPLET_HISTORY_INFO = 71, "FocusedAppletHistoryInfo";
    COMPOSITOR_INFO = 72, "CompositorInfo";
    BATTERY_CHARGE_INFO = 73, "BatteryChargeInfo";
    NAND_EXTENDED_CSD_DEPRECATED = 74, "NANDExtendedCsdDeprecated";
    NAND_PATROL_INFO = 75, "NANDPatrolInfo";
    NAND_ERROR_INFO = 76, "NANDErrorInfo";
    NAND_DRIVER_LOG = 77, "NANDDriverLog";
    SD_CARD_SIZE_SPEC = 78, "SdCardSizeSpec";
    SD_CARD_ERROR_INFO = 79, "SdCardErrorInfo";
    SD_CARD_DRIVER_LOG = 80, "SdCardDriverLog";
    FS_PROXY_ERROR_INFO = 81, "FsProxyErrorInfo";
    SYSTEM_APPLET_SCENE_INFO = 82, "SystemAppletSceneInfo";
    VIDEO_INFO = 83, "VideoInfo";
    GPU_ERROR_INFO = 84, "GpuErrorInfo";
    POWER_CLOCK_INFO = 85, "PowerClockInfo";
    ADSP_ERROR_INFO = 86, "AdspErrorInfo";
    NV_DISP_DEVICE_INFO = 87, "NvDispDeviceInfo";
    NV_DISP_DC_WINDOW_INFO = 88, "NvDispDcWindowInfo";
    NV_DISP_DP_MODE_INFO = 89, "NvDispDpModeInfo";
    NV_DISP_DP_LINK_SPEC = 90, "NvDispDpLinkSpec";
    NV_DISP_DP_LINK_STATUS = 91, "NvDispDpLinkStatus";
    NV_DISP_DP_HDCP_INFO = 92, "NvDispDpHdcpInfo";
    NV_DISP_DP_AUX_CEC_INFO = 93, "NvDispDpAuxCecInfo";
    NV_DISP_DC_INFO = 94, "NvDispDcInfo";
    NV_DISP_DSI_INFO = 95, "NvDispDsiInfo";
    NV_DISP_ERR_ID_INFO = 96, "NvDispErrIDInfo";
    SD_CARD_MOUNT_INFO = 97, "SdCardMountInfo";
    RETAIL_INTERACTIVE_DISPLAY_INFO = 98, "RetailInteractiveDisplayInfo";
    COMPOSITOR_STATE_INFO = 99, "CompositorStateInfo";
    COMPOSITOR_LAYER_INFO = 100, "CompositorLayerInfo";
    COMPOSITOR_DISPLAY_INFO = 101, "CompositorDisplayInfo";
    COMPOSITOR_HWC_INFO = 102, "CompositorHWCInfo";
    MONITOR_CAPABILITY = 103, "MonitorCapability";
    ERROR_REPORT_SHARE_PERMISSION_INFO = 104, "ErrorReportSharePermissionInfo";
    MULTIMEDIA_INFO = 105, "MultimediaInfo";
    CONNECTED_CONTROLLER_INFO = 106, "ConnectedControllerInfo";
    FS_MEMORY_INFO = 107, "FsMemoryInfo";
    USER_CLOCK_CONTEXT_INFO = 108, "UserClockContextInfo";
    NETWORK_CLOCK_CONTEXT_INFO = 109, "NetworkClockContextInfo";
    ACP_GENERAL_SETTINGS_INFO = 110, "AcpGeneralSettingsInfo";
    ACP_PLAY_LOG_SETTINGS_INFO = 111, "AcpPlayLogSettingsInfo";
    ACP_AOC_SETTINGS_INFO = 112, "AcpAocSettingsInfo";
    ACP_BCAT_SETTINGS_INFO = 113, "AcpBcatSettingsInfo";
    ACP_STORAGE_SETTINGS_INFO = 114, "AcpStorageSettingsInfo";
    ACP_RATING_SETTINGS_INFO = 115, "AcpRatingSettingsInfo";
    MONITOR_SETTINGS = 116, "MonitorSettings";
    REBOOTLESS_SYSTEM_UPDATE_VERSION_INFO = 117, "RebootlessSystemUpdateVersionInfo";
    NIFM_CONNECTION_TEST_INFO = 118, "NifmConnectionTestInfo";
    PCIE_LOGGED_STATE_INFO = 119, "PcieLoggedStateInfo";
    NETWORK_SECURITY_CERTIFICATE_INFO = 120, "NetworkSecurityCertificateInfo";
    ACP_NEIGHBOR_DETECTION_INFO = 121, "AcpNeighborDetectionInfo";
    GPU_CRASH_INFO = 122, "GpuCrashInfo";
    USB_STATE_INFO = 123, "UsbStateInfo";
    NV_HOST_ERR_INFO = 124, "NvHostErrInfo";
    RUNNING_ULA_INFO = 125, "RunningUlaInfo";
    INTERNAL_PANEL_INFO = 126, "InternalPanelInfo";
    RESOURCE_LIMIT_INFO = 127, "ResourceLimitInfo";
    RESOURCE_LIMIT_PEAK_INFO_DEPRECATED = 128, "ResourceLimitPeakInfoDeprecated";
    TOUCH_SCREEN_INFO = 129, "TouchScreenInfo";
    ACP_USER_ACCOUNT_SETTINGS_INFO = 130, "AcpUserAccountSettingsInfo";
    AUDIO_DEVICE_INFO = 131, "AudioDeviceInfo";
    ABNORMAL_WAKE_INFO = 132, "AbnormalWakeInfo";
    SERVICE_PROFILE_INFO = 133, "ServiceProfileInfo";
    BLUETOOTH_AUDIO_INFO_DEPRECATED = 134, "BluetoothAudioInfoDeprecated";
    BLUETOOTH_PAIRING_COUNT_INFO = 135, "BluetoothPairingCountInfo";
    FS_PROXY_ERROR_INFO2 = 136, "FsProxyErrorInfo2";
    BUILT_IN_WIRELESS_OUI_INFO = 137, "BuiltInWirelessOUIInfo";
    WIRELESS_APOUI_INFO = 138, "WirelessAPOUIInfo";
    ETHERNET_ADAPTER_OUI_INFO = 139, "EthernetAdapterOUIInfo";
    NAND_TYPE_INFO_DEPRECATED = 140, "NANDTypeInfoDeprecated";
    MICRO_SD_TYPE_INFO = 141, "MicroSDTypeInfo";
    ATTACHMENT_FILE_INFO = 142, "AttachmentFileInfo";
    WLAN_INFO = 143, "WlanInfo";
    HALF_AWAKE_STATE_INFO = 144, "HalfAwakeStateInfo";
    PCTL_SETTING_INFO = 145, "PctlSettingInfo";
    GAME_CARD_LOG_INFO = 146, "GameCardLogInfo";
    WLAN_IOCTL_ERROR_INFO = 147, "WlanIoctlErrorInfo";
    SD_CARD_ACTIVATION_INFO = 148, "SdCardActivationInfo";
    GAME_CARD_DETAILED_ERROR_INFO = 149, "GameCardDetailedErrorInfo";
    NETWORK_INFO2 = 150, "NetworkInfo2";
    SYSTEM_SETTING_INFO = 151, "SystemSettingInfo";
    MIGRATION_STATE_INFO = 152, "MigrationStateInfo";
    WIN_VD_INFO = 153, "WinVdInfo";
    PSC_TRANSITION_STATE_INFO = 154, "PscTransitionStateInfo";
    FS_PROXY_ERROR_INFO3 = 155, "FsProxyErrorInfo3";
    BLUETOOTH_ERROR_INFO = 156, "BluetoothErrorInfo";
    SYSTEM_CONFIG_INFO = 157, "SystemConfigInfo";
    CLOCK_CONTEXT_INFO = 158, "ClockContextInfo";
    TEST_NX = 1000, "TestNx";
    NAND_TYPE_INFO = 1001, "NANDTypeInfo";
    NAND_EXTENDED_CSD = 1002, "NANDExtendedCsd";
    BLUETOOTH_AUDIO_INFO = 1003, "BluetoothAudioInfo";
}

fields! {
    TEST_U64 = 0, "TestU64", TEST, U64;
    TEST_U32 = 1, "TestU32", TEST, U32;
    TEST_I64 = 2, "TestI64", TEST, I64;
    TEST_I32 = 3, "TestI32", TEST, I32;
    TEST_STRING = 4, "TestString", TEST, STRING;
    TEST_U8_ARRAY = 5, "TestU8Array", TEST, U8_ARRAY;
    TEST_U32_ARRAY = 6, "TestU32Array", TEST, U32_ARRAY;
    TEST_U64_ARRAY = 7, "TestU64Array", TEST, U64_ARRAY;
    TEST_I32_ARRAY = 8, "TestI32Array", TEST, I32_ARRAY;
    TEST_I64_ARRAY = 9, "TestI64Array", TEST, I64_ARRAY;
    ERROR_CODE = 10, "ErrorCode", ERROR_INFO, STRING;
    ERROR_DESCRIPTION = 11, "ErrorDescription", ERROR_INFO, STRING;
    OCCURRENCE_TIMESTAMP = 12, "OccurrenceTimestamp", ERROR_INFO_AUTO, I64;
    REPORT_IDENTIFIER = 13, "ReportIdentifier", ERROR_INFO_AUTO, STRING;
    CONNECTION_STATUS = 14, "ConnectionStatus", CONNECTION_STATUS_INFO, STRING;
    ACCESS_POINT_SSID = 15, "AccessPointSSID", ACCESS_POINT_INFO, STRING;
    ACCESS_POINT_SECURITY_TYPE = 16, "AccessPointSecurityType", ACCESS_POINT_INFO, STRING;
    RADIO_STRENGTH = 17, "RadioStrength", RADIO_STRENGTH_INFO, U32;
    NX_MAC_ADDRESS = 18, "NXMacAddress", NX_MAC_ADDRESS_INFO, STRING;
    IP_ADDRESS_ACQUISITION_METHOD = 19, "IPAddressAcquisitionMethod", NETWORK_INFO, U32;
    CURRENT_IP_ADDRESS = 20, "CurrentIPAddress", NETWORK_INFO, STRING;
    SUBNET_MASK = 21, "SubnetMask", NETWORK_INFO, STRING;
    GATEWAY_IP_ADDRESS = 22, "GatewayIPAddress", NETWORK_INFO, STRING;
    DNS_TYPE = 23, "DNSType", NETWORK_INFO, U32;
    PRIORITY_DNSIP_ADDRESS = 24, "PriorityDNSIPAddress", NETWORK_INFO, STRING;
    ALTERNATE_DNSIP_ADDRESS = 25, "AlternateDNSIPAddress", NETWORK_INFO, STRING;
    USE_PROXY_FLAG = 26, "UseProxyFlag", NETWORK_INFO, BOOL;
    PROXY_IP_ADDRESS = 27, "ProxyIPAddress", NETWORK_INFO, STRING;
    PROXY_PORT = 28, "ProxyPort", NETWORK_INFO, U32;
    PROXY_AUTO_AUTHENTICATE_FLAG = 29, "ProxyAutoAuthenticateFlag", NETWORK_INFO, BOOL;
    MTU = 30, "MTU", NETWORK_INFO, U32;
    CONNECT_AUTOMATICALLY_FLAG = 31, "ConnectAutomaticallyFlag", NETWORK_INFO, BOOL;
    USE_STEALTH_NETWORK_FLAG = 32, "UseStealthNetworkFlag", STEALTH_NETWORK_INFO, BOOL;
    LIMIT_HIGH_CAPACITY_FLAG = 33, "LimitHighCapacityFlag", LIMIT_HIGH_CAPACITY_INFO, BOOL;
    NAT_TYPE = 34, "NATType", NAT_TYPE_INFO, STRING;
    WIRELESS_AP_MAC_ADDRESS = 35, "WirelessAPMacAddress", WIRELESS_AP_MAC_ADDRESS_INFO, STRING;
    GLOBAL_IP_ADDRESS = 36, "GlobalIPAddress", GLOBAL_IP_ADDRESS_INFO, STRING;
    ENABLE_WIRELESS_INTERFACE_FLAG = 37, "EnableWirelessInterfaceFlag",
        ENABLE_WIRELESS_INTERFACE_INFO, BOOL;
    ENABLE_WIFI_FLAG = 38, "EnableWifiFlag", SYSTEM_CONFIG_INFO, BOOL;
    ENABLE_BLUETOOTH_FLAG = 39, "EnableBluetoothFlag", SYSTEM_CONFIG_INFO, BOOL;
    ENABLE_NFC_FLAG = 40, "EnableNFCFlag", SYSTEM_CONFIG_INFO, BOOL;
    NINTENDO_ZONE_SSID_LIST_VERSION = 41, "NintendoZoneSSIDListVersion",
        NINTENDO_ZONE_SSID_LIST_VERSION_INFO, STRING;
    LAN_ADAPTER_MAC_ADDRESS = 42, "LANAdapterMacAddress", LAN_ADAPTER_MAC_ADDRESS_INFO, STRING;
    APPLICATION_ID = 43, "ApplicationID", APPLICATION_INFO, STRING;
    APPLICATION_TITLE = 44, "ApplicationTitle", APPLICATION_INFO, STRING;
    APPLICATION_VERSION = 45, "ApplicationVersion", APPLICATION_INFO, STRING;
    APPLICATION_STORAGE_LOCATION = 46, "ApplicationStorageLocation", APPLICATION_INFO, STRING;
    DOWNLOAD_CONTENT_TYPE = 47, "DownloadContentType", OCCURRENCE_INFO, STRING;
    INSTALL_CONTENT_TYPE = 48, "InstallContentType", OCCURRENCE_INFO, STRING;
    CONSOLE_STARTING_UP_FLAG = 49, "ConsoleStartingUpFlag", OCCURRENCE_INFO, BOOL;
    SYSTEM_STARTING_UP_FLAG = 50, "SystemStartingUpFlag", OCCURRENCE_INFO, BOOL;
    CONSOLE_FIRST_INIT_FLAG = 51, "ConsoleFirstInitFlag", OCCURRENCE_INFO, BOOL;
    HOME_MENU_SCREEN_DISPLAYED_FLAG = 52, "HomeMenuScreenDisplayedFlag", OCCURRENCE_INFO, BOOL;
    DATA_MANAGEMENT_SCREEN_DISPLAYED_FLAG = 53, "DataManagementScreenDisplayedFlag",
        OCCURRENCE_INFO, BOOL;
    CONNECTION_TESTING_FLAG = 54, "ConnectionTestingFlag", OCCURRENCE_INFO, BOOL;
    APPLICATION_RUNNING_FLAG = 55, "ApplicationRunningFlag", OCCURRENCE_INFO, BOOL;
    DATA_CORRUPTION_DETECTED_FLAG = 56, "DataCorruptionDetectedFlag", OCCURRENCE_INFO, BOOL;
    PRODUCT_MODEL = 57, "ProductModel", PRODUCT_MODEL_INFO, STRING;
    CURRENT_LANGUAGE = 58, "CurrentLanguage", SYSTEM_CONFIG_INFO, STRING;
    USE_NETWORK_TIME_PROTOCOL_FLAG = 59, "UseNetworkTimeProtocolFlag", SYSTEM_CONFIG_INFO, BOOL;
    TIME_ZONE = 60, "TimeZone", SYSTEM_CONFIG_INFO, STRING;
    CONTROLLER_FIRMWARE = 61, "ControllerFirmware", CONTROLLER_FIRMWARE_INFO, STRING;
    VIDEO_OUTPUT_SETTING = 62, "VideoOutputSetting", VIDEO_OUTPUT_INFO, STRING;
    NAND_FREE_SPACE = 63, "NANDFreeSpace", NAND_FREE_SPACE_INFO, U64;
    SD_CARD_FREE_SPACE = 64, "SDCardFreeSpace", SD_CARD_FREE_SPACE_INFO, U64;
    SERIAL_NUMBER = 65, "SerialNumber", ERROR_INFO_AUTO, STRING;
    OS_VERSION = 66, "OsVersion", ERROR_INFO_AUTO, STRING;
    SCREEN_BRIGHTNESS_AUTO_ADJUST_FLAG = 67, "ScreenBrightnessAutoAdjustFlag",
        SCREEN_BRIGHTNESS_INFO, BOOL;
    HDMI_AUDIO_OUTPUT_MODE = 68, "HdmiAudioOutputMode", AUDIO_FORMAT_INFO, STRING;
    SPEAKER_AUDIO_OUTPUT_MODE = 69, "SpeakerAudioOutputMode", AUDIO_FORMAT_INFO, STRING;
    HEADPHONE_AUDIO_OUTPUT_MODE = 70, "HeadphoneAudioOutputMode", AUDIO_FORMAT_INFO, STRING;
    MUTE_ON_HEADSET_UNPLUGGED_FLAG = 71, "MuteOnHeadsetUnpluggedFlag", SYSTEM_CONFIG_INFO, BOOL;
    NUM_USER_REGISTERED = 72, "NumUserRegistered", NUM_USER_REGISTERED_INFO, I32;
    STORAGE_AUTO_ORGANIZE_FLAG = 73, "StorageAutoOrganizeFlag", DATA_DELETION_INFO, BOOL;
    CONTROLLER_VIBRATION_VOLUME = 74, "ControllerVibrationVolume", SYSTEM_CONFIG_INFO, STRING;
    LOCK_SCREEN_FLAG = 75, "LockScreenFlag", SYSTEM_CONFIG_INFO, BOOL;
    INTERNAL_BATTERY_LOT_NUMBER = 76, "InternalBatteryLotNumber",
        INTERNAL_BATTERY_LOT_NUMBER_INFO, STRING;
    LEFT_CONTROLLER_SERIAL_NUMBER = 77, "LeftControllerSerialNumber",
        LEFT_CONTROLLER_SERIAL_NUMBER_INFO, STRING;
    RIGHT_CONTROLLER_SERIAL_NUMBER = 78, "RightControllerSerialNumber",
        RIGHT_CONTROLLER_SERIAL_NUMBER_INFO, STRING;
    NOTIFY_IN_GAME_DOWNLOAD_COMPLETION_FLAG = 79, "NotifyInGameDownloadCompletionFlag",
        SYSTEM_CONFIG_INFO, BOOL;
    NOTIFICATION_SOUND_FLAG = 80, "NotificationSoundFlag", SYSTEM_CONFIG_INFO, BOOL;
    TV_RESOLUTION_SETTING = 81, "TVResolutionSetting", TV_INFO, STRING;
    RGB_RANGE_SETTING = 82, "RGBRangeSetting", TV_INFO, STRING;
    REDUCE_SCREEN_BURN_FLAG = 83, "ReduceScreenBurnFlag", TV_INFO, BOOL;
    TV_ALLOWS_CEC_FLAG = 84, "TVAllowsCecFlag", TV_INFO, BOOL;
    HANDHELD_MODE_TIME_TO_SCREEN_SLEEP = 85, "HandheldModeTimeToScreenSleep",
        SYSTEM_CONFIG_INFO, STRING;
    CONSOLE_MODE_TIME_TO_SCREEN_SLEEP = 86, "ConsoleModeTimeToScreenSleep",
        SYSTEM_CONFIG_INFO, STRING;
    STOP_AUTO_SLEEP_DURING_CONTENT_PLAY_FLAG = 87, "StopAutoSleepDuringContentPlayFlag",
        SYSTEM_CONFIG_INFO, BOOL;
    LAST_CONNECTION_TEST_DOWNLOAD_SPEED = 88, "LastConnectionTestDownloadSpeed",
        CONNECTION_INFO, U32;
    LAST_CONNECTION_TEST_UPLOAD_SPEED = 89, "LastConnectionTestUploadSpeed", CONNECTION_INFO, U32;
    DEPRECATED_SERVER_FQDN = 90, "DEPRECATED_ServerFQDN", NETWORK_ERROR_INFO, STRING;
    HTTP_REQUEST_CONTENTS = 91, "HTTPRequestContents", NETWORK_ERROR_INFO, STRING;
    HTTP_REQUEST_RESPONSE_CONTENTS = 92, "HTTPRequestResponseContents", NETWORK_ERROR_INFO, STRING;
    EDGE_SERVER_IP_ADDRESS = 93, "EdgeServerIPAddress", NETWORK_ERROR_INFO, STRING;
    CDN_CONTENT_PATH = 94, "CDNContentPath", NETWORK_ERROR_INFO, STRING;
    FILE_ACCESS_PATH = 95, "FileAccessPath", FILE_ACCESS_PATH_INFO, STRING;
    GAME_CARD_CID = 96, "GameCardCID", GAME_CARD_CID_INFO, U8_ARRAY;
    NANDCID_DEPRECATED = 97, "NANDCIDDeprecated", NANDCID_INFO_DEPRECATED, U8_ARRAY;
    MICRO_SDCID_DEPRECATED = 98, "MicroSDCIDDeprecated", MICRO_SDCID_INFO_DEPRECATED, U8_ARRAY;
    NAND_SPEED_MODE = 99, "NANDSpeedMode", NAND_SPEED_MODE_INFO, STRING;
    MICRO_SD_SPEED_MODE = 100, "MicroSDSpeedMode", MICRO_SD_SPEED_MODE_INFO, STRING;
    GAME_CARD_SPEED_MODE = 101, "GameCardSpeedMode", GAME_CARD_SPEED_MODE_INFO, STRING;
    USER_ACCOUNT_INTERNAL_ID = 102, "UserAccountInternalID", USER_ACCOUNT_INTERNAL_ID_INFO, STRING;
    NETWORK_SERVICE_ACCOUNT_INTERNAL_ID = 103, "NetworkServiceAccountInternalID",
        NETWORK_SERVICE_ACCOUNT_INTERNAL_ID_INFO, STRING;
    NINTENDO_ACCOUNT_INTERNAL_ID = 104, "NintendoAccountInternalID",
        NINTENDO_ACCOUNT_INTERNAL_ID_INFO, STRING;
    USB3_AVAILABLE_FLAG = 105, "USB3AvailableFlag", USB3_AVAILABLE_INFO, BOOL;
    CALL_STACK = 106, "CallStack", CALL_STACK_INFO, STRING;
    SYSTEM_STARTUP_LOG = 107, "SystemStartupLog", SYSTEM_STARTUP_LOG_INFO, STRING;
    REGION_SETTING = 108, "RegionSetting", REGION_SETTING_INFO, STRING;
    NINTENDO_ZONE_CONNECTED_FLAG = 109, "NintendoZoneConnectedFlag",
        NINTENDO_ZONE_CONNECTED_INFO, BOOL;
    FORCED_SLEEP_HIGH_TEMPERATURE_READING = 110, "ForcedSleepHighTemperatureReading",
        FORCE_SLEEP_INFO, U32;
    FORCED_SLEEP_FAN_SPEED_READING = 111, "ForcedSleepFanSpeedReading", FORCE_SLEEP_INFO, U32;
    FORCED_SLEEP_HW_INFO = 112, "ForcedSleepHWInfo", FORCE_SLEEP_INFO, STRING;
    ABNORMAL_POWER_STATE_INFO = 113, "AbnormalPowerStateInfo", CHARGER_INFO, U32;
    SCREEN_BRIGHTNESS_LEVEL = 114, "ScreenBrightnessLevel", SCREEN_BRIGHTNESS_INFO, STRING;
    PROGRAM_ID = 115, "ProgramId", ERROR_INFO, STRING;
    ABORT_FLAG = 116, "AbortFlag", ERROR_INFO, BOOL;
    REPORT_VISIBILITY_FLAG = 117, "ReportVisibilityFlag", ERROR_INFO_AUTO, BOOL;
    FATAL_FLAG = 118, "FatalFlag", ERROR_INFO, BOOL;
    OCCURRENCE_TIMESTAMP_NET = 119, "OccurrenceTimestampNet", ERROR_INFO_AUTO, I64;
    RESULT_BACKTRACE = 120, "ResultBacktrace", ERROR_INFO, U32_ARRAY;
    GENERAL_REGISTER_AARCH32 = 121, "GeneralRegisterAarch32", ERROR_INFO, U32_ARRAY;
    STACK_BACKTRACE32 = 122, "StackBacktrace32", ERROR_INFO, U32_ARRAY;
    EXCEPTION_INFO_AARCH32 = 123, "ExceptionInfoAarch32", ERROR_INFO, U32_ARRAY;
    GENERAL_REGISTER_AARCH64 = 124, "GeneralRegisterAarch64", ERROR_INFO, U64_ARRAY;
    EXCEPTION_INFO_AARCH64 = 125, "ExceptionInfoAarch64", ERROR_INFO, U64_ARRAY;
    STACK_BACKTRACE64 = 126, "StackBacktrace64", ERROR_INFO, U64_ARRAY;
    REGISTER_SET_FLAG32 = 127, "RegisterSetFlag32", ERROR_INFO, U32;
    REGISTER_SET_FLAG64 = 128, "RegisterSetFlag64", ERROR_INFO, U64;
    PROGRAM_MAPPED_ADDR32 = 129, "ProgramMappedAddr32", ERROR_INFO, U32;
    PROGRAM_MAPPED_ADDR64 = 130, "ProgramMappedAddr64", ERROR_INFO, U64;
    ABORT_TYPE = 131, "AbortType", ERROR_INFO, U32;
    PRIVATE_OS_VERSION = 132, "PrivateOsVersion", ERROR_INFO_AUTO, STRING;
    CURRENT_SYSTEM_POWER_STATE = 133, "CurrentSystemPowerState", SYSTEM_POWER_STATE_INFO, U32;
    PREVIOUS_SYSTEM_POWER_STATE = 134, "PreviousSystemPowerState", SYSTEM_POWER_STATE_INFO, U32;
    DESTINATION_SYSTEM_POWER_STATE = 135, "DestinationSystemPowerState",
        SYSTEM_POWER_STATE_INFO, U32;
    PSC_TRANSITION_CURRENT_STATE = 136, "PscTransitionCurrentState", ERROR_INFO, U32;
    PSC_TRANSITION_PREVIOUS_STATE = 137, "PscTransitionPreviousState", ERROR_INFO, U32;
    PSC_INITIALIZED_LIST = 138, "PscInitializedList", ERROR_INFO, U8_ARRAY;
    PSC_CURRENT_PM_STATE_LIST = 139, "PscCurrentPmStateList", ERROR_INFO, U32_ARRAY;
    PSC_NEXT_PM_STATE_LIST = 140, "PscNextPmStateList", ERROR_INFO, U32_ARRAY;
    PERFORMANCE_MODE = 141, "PerformanceMode", PERFORMANCE_INFO, I32;
    PERFORMANCE_CONFIGURATION = 142, "PerformanceConfiguration", PERFORMANCE_INFO, U32;
    THROTTLED = 143, "Throttled", THROTTLING_INFO, BOOL;
    THROTTLING_DURATION = 144, "ThrottlingDuration", THROTTLING_INFO, I64;
    THROTTLING_TIMESTAMP = 145, "ThrottlingTimestamp", THROTTLING_INFO, I64;
    GAME_CARD_CRC_ERROR_COUNT = 146, "GameCardCrcErrorCount", GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_ASIC_CRC_ERROR_COUNT = 147, "GameCardAsicCrcErrorCount", GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_REFRESH_COUNT = 148, "GameCardRefreshCount", GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_READ_RETRY_COUNT = 149, "GameCardReadRetryCount", GAME_CARD_ERROR_INFO, U32;
    EDID_BLOCK = 150, "EdidBlock", EDID_INFO, U8_ARRAY;
    EDID_EXTENSION_BLOCK = 151, "EdidExtensionBlock", EDID_INFO, U8_ARRAY;
    CREATE_PROCESS_FAILURE_FLAG = 152, "CreateProcessFailureFlag", ERROR_INFO, BOOL;
    TEMPERATURE_PCB = 153, "TemperaturePcb", THERMAL_INFO, I32;
    TEMPERATURE_SOC = 154, "TemperatureSoc", THERMAL_INFO, I32;
    CURRENT_FAN_DUTY = 155, "CurrentFanDuty", THERMAL_INFO, I32;
    LAST_DVFS_THRESHOLD_TRIPPED_DEPRECATED = 156, "LastDvfsThresholdTrippedDeprecated",
        THERMAL_INFO, I32;
    CRADLE_PDC_H_FW_VERSION = 157, "CradlePdcHFwVersion", CRADLE_FIRMWARE_INFO, U32;
    CRADLE_PDC_A_FW_VERSION = 158, "CradlePdcAFwVersion", CRADLE_FIRMWARE_INFO, U32;
    CRADLE_MCU_FW_VERSION = 159, "CradleMcuFwVersion", CRADLE_FIRMWARE_INFO, U32;
    CRADLE_DP2_HDMI_FW_VERSION = 160, "CradleDp2HdmiFwVersion", CRADLE_FIRMWARE_INFO, U32;
    RUNNING_APPLICATION_ID = 161, "RunningApplicationId", RUNNING_APPLICATION_INFO, STRING;
    RUNNING_APPLICATION_TITLE = 162, "RunningApplicationTitle", RUNNING_APPLICATION_INFO, STRING;
    RUNNING_APPLICATION_VERSION = 163, "RunningApplicationVersion",
        RUNNING_APPLICATION_INFO, STRING;
    RUNNING_APPLICATION_STORAGE_LOCATION = 164, "RunningApplicationStorageLocation",
        RUNNING_APPLICATION_INFO, STRING;
    RUNNING_APPLET_LIST = 165, "RunningAppletList", RUNNING_APPLET_INFO, U64_ARRAY;
    FOCUSED_APPLET_HISTORY = 166, "FocusedAppletHistory", FOCUSED_APPLET_HISTORY_INFO, U64_ARRAY;
    COMPOSITOR_STATE = 167, "CompositorState", COMPOSITOR_STATE_INFO, STRING;
    COMPOSITOR_LAYER_STATE = 168, "CompositorLayerState", COMPOSITOR_LAYER_INFO, STRING;
    COMPOSITOR_DISPLAY_STATE = 169, "CompositorDisplayState", COMPOSITOR_DISPLAY_INFO, STRING;
    COMPOSITOR_HWC_STATE = 170, "CompositorHWCState", COMPOSITOR_HWC_INFO, STRING;
    INPUT_CURRENT_LIMIT = 171, "InputCurrentLimit", BATTERY_CHARGE_INFO, I32;
    BOOST_MODE_CURRENT_LIMIT_DEPRECATED = 172, "BoostModeCurrentLimitDeprecated",
        BATTERY_CHARGE_INFO, I32;
    FAST_CHARGE_CURRENT_LIMIT = 173, "FastChargeCurrentLimit", BATTERY_CHARGE_INFO, I32;
    CHARGE_VOLTAGE_LIMIT = 174, "ChargeVoltageLimit", BATTERY_CHARGE_INFO, I32;
    CHARGE_CONFIGURATION_DEPRECATED = 175, "ChargeConfigurationDeprecated",
        BATTERY_CHARGE_INFO, I32;
    HIZ_MODE_DEPRECATED = 176, "HizModeDeprecated", BATTERY_CHARGE_INFO, BOOL;
    CHARGE_ENABLED = 177, "ChargeEnabled", BATTERY_CHARGE_INFO, BOOL;
    POWER_SUPPLY_PATH_DEPRECATED = 178, "PowerSupplyPathDeprecated", BATTERY_CHARGE_INFO, I32;
    BATTERY_TEMPERATURE = 179, "BatteryTemperature", BATTERY_CHARGE_INFO, I32;
    BATTERY_CHARGE_PERCENT = 180, "BatteryChargePercent", BATTERY_CHARGE_INFO, I32;
    BATTERY_CHARGE_VOLTAGE = 181, "BatteryChargeVoltage", BATTERY_CHARGE_INFO, I32;
    BATTERY_AGE = 182, "BatteryAge", BATTERY_CHARGE_INFO, I32;
    POWER_ROLE = 183, "PowerRole", BATTERY_CHARGE_INFO, I32;
    POWER_SUPPLY_TYPE = 184, "PowerSupplyType", BATTERY_CHARGE_INFO, I32;
    POWER_SUPPLY_VOLTAGE = 185, "PowerSupplyVoltage", BATTERY_CHARGE_INFO, I32;
    POWER_SUPPLY_CURRENT = 186, "PowerSupplyCurrent", BATTERY_CHARGE_INFO, I32;
    FAST_BATTERY_CHARGING_ENABLED = 187, "FastBatteryChargingEnabled", BATTERY_CHARGE_INFO, BOOL;
    CONTROLLER_POWER_SUPPLY_ACQUIRED_DEPRECATED = 188, "ControllerPowerSupplyAcquiredDeprecated",
        BATTERY_CHARGE_INFO, BOOL;
    OTG_REQUESTED_DEPRECATED = 189, "OtgRequestedDeprecated", BATTERY_CHARGE_INFO, BOOL;
    NAND_PRE_EOL_INFO_DEPRECATED = 190, "NANDPreEolInfoDeprecated",
        NAND_EXTENDED_CSD_DEPRECATED, U32;
    NAND_DEVICE_LIFE_TIME_EST_TYP_A_DEPRECATED = 191, "NANDDeviceLifeTimeEstTypADeprecated",
        NAND_EXTENDED_CSD_DEPRECATED, U32;
    NAND_DEVICE_LIFE_TIME_EST_TYP_B_DEPRECATED = 192, "NANDDeviceLifeTimeEstTypBDeprecated",
        NAND_EXTENDED_CSD_DEPRECATED, U32;
    NAND_PATROL_COUNT = 193, "NANDPatrolCount", NAND_PATROL_INFO, U32;
    NAND_NUM_ACTIVATION_FAILURES = 194, "NANDNumActivationFailures", NAND_ERROR_INFO, U32;
    NAND_NUM_ACTIVATION_ERROR_CORRECTIONS = 195, "NANDNumActivationErrorCorrections",
        NAND_ERROR_INFO, U32;
    NAND_NUM_READ_WRITE_FAILURES = 196, "NANDNumReadWriteFailures", NAND_ERROR_INFO, U32;
    NAND_NUM_READ_WRITE_ERROR_CORRECTIONS = 197, "NANDNumReadWriteErrorCorrections",
        NAND_ERROR_INFO, U32;
    NAND_ERROR_LOG = 198, "NANDErrorLog", NAND_DRIVER_LOG, STRING;
    SD_CARD_USER_AREA_SIZE = 199, "SdCardUserAreaSize", SD_CARD_SIZE_SPEC, I64;
    SD_CARD_PROTECTED_AREA_SIZE = 200, "SdCardProtectedAreaSize", SD_CARD_SIZE_SPEC, I64;
    SD_CARD_NUM_ACTIVATION_FAILURES = 201, "SdCardNumActivationFailures", SD_CARD_ERROR_INFO, U32;
    SD_CARD_NUM_ACTIVATION_ERROR_CORRECTIONS = 202, "SdCardNumActivationErrorCorrections",
        SD_CARD_ERROR_INFO, U32;
    SD_CARD_NUM_READ_WRITE_FAILURES = 203, "SdCardNumReadWriteFailures", SD_CARD_ERROR_INFO, U32;
    SD_CARD_NUM_READ_WRITE_ERROR_CORRECTIONS = 204, "SdCardNumReadWriteErrorCorrections",
        SD_CARD_ERROR_INFO, U32;
    SD_CARD_ERROR_LOG = 205, "SdCardErrorLog", SD_CARD_DRIVER_LOG, STRING;
    ENCRYPTION_KEY = 206, "EncryptionKey", ERROR_INFO, U8_ARRAY;
    ENCRYPTED_EXCEPTION_INFO = 207, "EncryptedExceptionInfo", ERROR_INFO, U8_ARRAY;
    GAME_CARD_TIMEOUT_RETRY_ERROR_COUNT = 208, "GameCardTimeoutRetryErrorCount",
        GAME_CARD_ERROR_INFO, U32;
    FS_REMOUNT_FOR_DATA_CORRUPT_COUNT = 209, "FsRemountForDataCorruptCount",
        FS_PROXY_ERROR_INFO, U32;
    FS_REMOUNT_FOR_DATA_CORRUPT_RETRY_OUT_COUNT = 210, "FsRemountForDataCorruptRetryOutCount",
        FS_PROXY_ERROR_INFO, U32;
    GAME_CARD_INSERTION_COUNT = 211, "GameCardInsertionCount", GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_REMOVAL_COUNT = 212, "GameCardRemovalCount", GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_ASIC_INITIALIZE_COUNT = 213, "GameCardAsicInitializeCount", GAME_CARD_ERROR_INFO, U32;
    TEST_U16 = 214, "TestU16", TEST, U16;
    TEST_U8 = 215, "TestU8", TEST, U8;
    TEST_I16 = 216, "TestI16", TEST, I16;
    TEST_I8 = 217, "TestI8", TEST, I8;
    SYSTEM_APPLET_SCENE = 218, "SystemAppletScene", SYSTEM_APPLET_SCENE_INFO, U8;
    CODEC_TYPE = 219, "CodecType", VIDEO_INFO, U32;
    DECODE_BUFFERS = 220, "DecodeBuffers", VIDEO_INFO, U32;
    FRAME_WIDTH = 221, "FrameWidth", VIDEO_INFO, I32;
    FRAME_HEIGHT = 222, "FrameHeight", VIDEO_INFO, I32;
    COLOR_PRIMARIES = 223, "ColorPrimaries", VIDEO_INFO, U8;
    TRANSFER_CHARACTERISTICS = 224, "TransferCharacteristics", VIDEO_INFO, U8;
    MATRIX_COEFFICIENTS = 225, "MatrixCoefficients", VIDEO_INFO, U8;
    DISPLAY_WIDTH = 226, "DisplayWidth", VIDEO_INFO, I32;
    DISPLAY_HEIGHT = 227, "DisplayHeight", VIDEO_INFO, I32;
    DAR_WIDTH = 228, "DARWidth", VIDEO_INFO, I32;
    DAR_HEIGHT = 229, "DARHeight", VIDEO_INFO, I32;
    COLOR_FORMAT = 230, "ColorFormat", VIDEO_INFO, U32;
    COLOR_SPACE = 231, "ColorSpace", VIDEO_INFO, STRING;
    SURFACE_LAYOUT = 232, "SurfaceLayout", VIDEO_INFO, STRING;
    BIT_STREAM = 233, "BitStream", VIDEO_INFO, U8_ARRAY;
    VIDEO_DEC_STATE = 234, "VideoDecState", VIDEO_INFO, STRING;
    GPU_ERROR_CHANNEL_ID = 235, "GpuErrorChannelId", GPU_ERROR_INFO, U32;
    GPU_ERROR_ARU_ID = 236, "GpuErrorAruId", GPU_ERROR_INFO, U64;
    GPU_ERROR_TYPE = 237, "GpuErrorType", GPU_ERROR_INFO, U32;
    GPU_ERROR_FAULT_INFO = 238, "GpuErrorFaultInfo", GPU_ERROR_INFO, U32;
    GPU_ERROR_WRITE_ACCESS = 239, "GpuErrorWriteAccess", GPU_ERROR_INFO, BOOL;
    GPU_ERROR_FAULT_ADDRESS = 240, "GpuErrorFaultAddress", GPU_ERROR_INFO, U64;
    GPU_ERROR_FAULT_UNIT = 241, "GpuErrorFaultUnit", GPU_ERROR_INFO, U32;
    GPU_ERROR_FAULT_TYPE = 242, "GpuErrorFaultType", GPU_ERROR_INFO, U32;
    GPU_ERROR_HW_CONTEXT_POINTER = 243, "GpuErrorHwContextPointer", GPU_ERROR_INFO, U64;
    GPU_ERROR_CONTEXT_STATUS = 244, "GpuErrorContextStatus", GPU_ERROR_INFO, U32;
    GPU_ERROR_PBDMA_INTR = 245, "GpuErrorPbdmaIntr", GPU_ERROR_INFO, U32;
    GPU_ERROR_PBDMA_ERROR_TYPE = 246, "GpuErrorPbdmaErrorType", GPU_ERROR_INFO, U32;
    GPU_ERROR_PBDMA_HEADER_SHADOW = 247, "GpuErrorPbdmaHeaderShadow", GPU_ERROR_INFO, U32;
    GPU_ERROR_PBDMA_HEADER = 248, "GpuErrorPbdmaHeader", GPU_ERROR_INFO, U32;
    GPU_ERROR_PBDMA_GP_SHADOW0 = 249, "GpuErrorPbdmaGpShadow0", GPU_ERROR_INFO, U32;
    GPU_ERROR_PBDMA_GP_SHADOW1 = 250, "GpuErrorPbdmaGpShadow1", GPU_ERROR_INFO, U32;
    ACCESS_POINT_CHANNEL = 251, "AccessPointChannel", ACCESS_POINT_INFO, U16;
    THREAD_NAME = 252, "ThreadName", ERROR_INFO, STRING;
    ADSP_EXCEPTION_REGISTERS_DEPRECATED = 253, "AdspExceptionRegistersDeprecated",
        ADSP_ERROR_INFO, U32_ARRAY;
    ADSP_EXCEPTION_SPSR_DEPRECATED = 254, "AdspExceptionSpsrDeprecated", ADSP_ERROR_INFO, U32;
    ADSP_EXCEPTION_PROGRAM_COUNTER = 255, "AdspExceptionProgramCounter", ADSP_ERROR_INFO, U32;
    ADSP_EXCEPTION_LINK_REGISTER = 256, "AdspExceptionLinkRegister", ADSP_ERROR_INFO, U32;
    ADSP_EXCEPTION_STACK_POINTER = 257, "AdspExceptionStackPointer", ADSP_ERROR_INFO, U32;
    ADSP_EXCEPTION_ARM_MODE_REGISTERS_DEPRECATED = 258, "AdspExceptionArmModeRegistersDeprecated",
        ADSP_ERROR_INFO, U32_ARRAY;
    ADSP_EXCEPTION_STACK_ADDRESS_DEPRECATED = 259, "AdspExceptionStackAddressDeprecated",
        ADSP_ERROR_INFO, U32;
    ADSP_EXCEPTION_STACK_DUMP_DEPRECATED = 260, "AdspExceptionStackDumpDeprecated",
        ADSP_ERROR_INFO, U32_ARRAY;
    ADSP_EXCEPTION_REASON_DEPRECATED = 261, "AdspExceptionReasonDeprecated", ADSP_ERROR_INFO, U32;
    OSCILLATOR_CLOCK_DEPRECATED = 262, "OscillatorClockDeprecated", POWER_CLOCK_INFO, U32;
    CPU_DVFS_TABLE_CLOCKS_DEPRECATED = 263, "CpuDvfsTableClocksDeprecated",
        POWER_CLOCK_INFO, U32_ARRAY;
    CPU_DVFS_TABLE_VOLTAGES_DEPRECATED = 264, "CpuDvfsTableVoltagesDeprecated",
        POWER_CLOCK_INFO, I32_ARRAY;
    GPU_DVFS_TABLE_CLOCKS_DEPRECATED = 265, "GpuDvfsTableClocksDeprecated",
        POWER_CLOCK_INFO, U32_ARRAY;
    GPU_DVFS_TABLE_VOLTAGES_DEPRECATED = 266, "GpuDvfsTableVoltagesDeprecated",
        POWER_CLOCK_INFO, I32_ARRAY;
    EMC_DVFS_TABLE_CLOCKS_DEPRECATED = 267, "EmcDvfsTableClocksDeprecated",
        POWER_CLOCK_INFO, U32_ARRAY;
    EMC_DVFS_TABLE_VOLTAGES_DEPRECATED = 268, "EmcDvfsTableVoltagesDeprecated",
        POWER_CLOCK_INFO, I32_ARRAY;
    MODULE_CLOCK_FREQUENCIES = 269, "ModuleClockFrequencies", POWER_CLOCK_INFO, U32_ARRAY;
    MODULE_CLOCK_ENABLE_FLAGS_DEPRECATED = 270, "ModuleClockEnableFlagsDeprecated",
        POWER_CLOCK_INFO, U8_ARRAY;
    MODULE_POWER_ENABLE_FLAGS_DEPRECATED = 271, "ModulePowerEnableFlagsDeprecated",
        POWER_CLOCK_INFO, U8_ARRAY;
    MODULE_RESET_ASSERT_FLAGS = 272, "ModuleResetAssertFlags", POWER_CLOCK_INFO, U8_ARRAY;
    MODULE_MINIMUM_VOLTAGE_CLOCK_RATES = 273, "ModuleMinimumVoltageClockRates",
        POWER_CLOCK_INFO, U32_ARRAY;
    POWER_DOMAIN_ENABLE_FLAGS_DEPRECATED = 274, "PowerDomainEnableFlagsDeprecated",
        POWER_CLOCK_INFO, U8_ARRAY;
    POWER_DOMAIN_VOLTAGES_DEPRECATED = 275, "PowerDomainVoltagesDeprecated",
        POWER_CLOCK_INFO, I32_ARRAY;
    ACCESS_POINT_RSSI = 276, "AccessPointRssi", RADIO_STRENGTH_INFO, I32;
    FUSE_INFO_DEPRECATED = 277, "FuseInfoDeprecated", POWER_CLOCK_INFO, U32_ARRAY;
    VIDEO_LOG = 278, "VideoLog", VIDEO_INFO, STRING;
    GAME_CARD_DEVICE_ID = 279, "GameCardDeviceId", GAME_CARD_CID_INFO, U8_ARRAY;
    GAME_CARD_ASIC_REINITIALIZE_COUNT = 280, "GameCardAsicReinitializeCount",
        GAME_CARD_ERROR_INFO, U16;
    GAME_CARD_ASIC_REINITIALIZE_FAILURE_COUNT = 281, "GameCardAsicReinitializeFailureCount",
        GAME_CARD_ERROR_INFO, U16;
    GAME_CARD_ASIC_REINITIALIZE_FAILURE_DETAIL = 282, "GameCardAsicReinitializeFailureDetail",
        GAME_CARD_ERROR_INFO, U16;
    GAME_CARD_REFRESH_SUCCESS_COUNT = 283, "GameCardRefreshSuccessCount", GAME_CARD_ERROR_INFO, U16;
    GAME_CARD_AWAKEN_COUNT = 284, "GameCardAwakenCount", GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_AWAKEN_FAILURE_COUNT = 285, "GameCardAwakenFailureCount", GAME_CARD_ERROR_INFO, U16;
    GAME_CARD_READ_COUNT_FROM_INSERT = 286, "GameCardReadCountFromInsert",
        GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_READ_COUNT_FROM_AWAKEN = 287, "GameCardReadCountFromAwaken",
        GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_LAST_READ_ERROR_PAGE_ADDRESS = 288, "GameCardLastReadErrorPageAddress",
        GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_LAST_READ_ERROR_PAGE_COUNT = 289, "GameCardLastReadErrorPageCount",
        GAME_CARD_ERROR_INFO, U32;
    APPLET_MANAGER_CONTEXT_TRACE = 290, "AppletManagerContextTrace", ERROR_INFO, I32_ARRAY;
    NV_DISP_IS_REGISTERED = 291, "NvDispIsRegistered", NV_DISP_DEVICE_INFO, BOOL;
    NV_DISP_IS_SUSPEND = 292, "NvDispIsSuspend", NV_DISP_DEVICE_INFO, BOOL;
    NV_DISP_DC0_SURFACE_NUM = 293, "NvDispDC0SurfaceNum", NV_DISP_DEVICE_INFO, I32_ARRAY;
    NV_DISP_DC1_SURFACE_NUM = 294, "NvDispDC1SurfaceNum", NV_DISP_DEVICE_INFO, I32_ARRAY;
    NV_DISP_WINDOW_SRC_RECT_X = 295, "NvDispWindowSrcRectX", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_SRC_RECT_Y = 296, "NvDispWindowSrcRectY", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_SRC_RECT_WIDTH = 297, "NvDispWindowSrcRectWidth", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_SRC_RECT_HEIGHT = 298, "NvDispWindowSrcRectHeight", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_DST_RECT_X = 299, "NvDispWindowDstRectX", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_DST_RECT_Y = 300, "NvDispWindowDstRectY", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_DST_RECT_WIDTH = 301, "NvDispWindowDstRectWidth", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_DST_RECT_HEIGHT = 302, "NvDispWindowDstRectHeight", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_INDEX = 303, "NvDispWindowIndex", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_BLEND_OPERATION = 304, "NvDispWindowBlendOperation", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_ALPHA_OPERATION = 305, "NvDispWindowAlphaOperation", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_DEPTH = 306, "NvDispWindowDepth", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_ALPHA = 307, "NvDispWindowAlpha", NV_DISP_DC_WINDOW_INFO, U8;
    NV_DISP_WINDOW_H_FILTER = 308, "NvDispWindowHFilter", NV_DISP_DC_WINDOW_INFO, BOOL;
    NV_DISP_WINDOW_V_FILTER = 309, "NvDispWindowVFilter", NV_DISP_DC_WINDOW_INFO, BOOL;
    NV_DISP_WINDOW_OPTIONS = 310, "NvDispWindowOptions", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_WINDOW_SYNC_POINT_ID = 311, "NvDispWindowSyncPointId", NV_DISP_DC_WINDOW_INFO, U32;
    NV_DISP_DP_SOR_POWER = 312, "NvDispDPSorPower", NV_DISP_DP_MODE_INFO, BOOL;
    NV_DISP_DP_CLK_TYPE = 313, "NvDispDPClkType", NV_DISP_DP_MODE_INFO, U8;
    NV_DISP_DP_ENABLE = 314, "NvDispDPEnable", NV_DISP_DP_MODE_INFO, U32;
    NV_DISP_DP_STATE = 315, "NvDispDPState", NV_DISP_DP_MODE_INFO, U32;
    NV_DISP_DP_EDID = 316, "NvDispDPEdid", NV_DISP_DP_MODE_INFO, U8_ARRAY;
    NV_DISP_DP_EDID_SIZE = 317, "NvDispDPEdidSize", NV_DISP_DP_MODE_INFO, U32;
    NV_DISP_DP_EDID_EXT_SIZE = 318, "NvDispDPEdidExtSize", NV_DISP_DP_MODE_INFO, U32;
    NV_DISP_DP_FAKE_MODE = 319, "NvDispDPFakeMode", NV_DISP_DP_MODE_INFO, BOOL;
    NV_DISP_DP_MODE_NUMBER = 320, "NvDispDPModeNumber", NV_DISP_DP_MODE_INFO, U32;
    NV_DISP_DP_PLUG_IN_OUT = 321, "NvDispDPPlugInOut", NV_DISP_DP_MODE_INFO, BOOL;
    NV_DISP_DP_AUX_INT_HANDLER = 322, "NvDispDPAuxIntHandler", NV_DISP_DP_MODE_INFO, BOOL;
    NV_DISP_DP_FORCE_MAX_LINK_BW = 323, "NvDispDPForceMaxLinkBW", NV_DISP_DP_MODE_INFO, BOOL;
    NV_DISP_DP_IS_CONNECTED = 324, "NvDispDPIsConnected", NV_DISP_DP_MODE_INFO, BOOL;
    NV_DISP_DP_LINK_VALID = 325, "NvDispDPLinkValid", NV_DISP_DP_LINK_SPEC, BOOL;
    NV_DISP_DP_LINK_MAX_BW = 326, "NvDispDPLinkMaxBW", NV_DISP_DP_LINK_SPEC, U8;
    NV_DISP_DP_LINK_MAX_LANE_COUNT = 327, "NvDispDPLinkMaxLaneCount", NV_DISP_DP_LINK_SPEC, U8;
    NV_DISP_DP_LINK_DOWN_SPREAD = 328, "NvDispDPLinkDownSpread", NV_DISP_DP_LINK_SPEC, BOOL;
    NV_DISP_DP_LINK_SUPPORT_ENHANCED_FRAMING = 329, "NvDispDPLinkSupportEnhancedFraming",
        NV_DISP_DP_LINK_SPEC, BOOL;
    NV_DISP_DP_LINK_BPP = 330, "NvDispDPLinkBpp", NV_DISP_DP_LINK_SPEC, U32;
    NV_DISP_DP_LINK_SCARAMBER_CAP = 331, "NvDispDPLinkScaramberCap", NV_DISP_DP_LINK_SPEC, BOOL;
    NV_DISP_DP_LINK_BW = 332, "NvDispDPLinkBW", NV_DISP_DP_LINK_STATUS, U8;
    NV_DISP_DP_LINK_LANE_COUNT = 333, "NvDispDPLinkLaneCount", NV_DISP_DP_LINK_STATUS, U8;
    NV_DISP_DP_LINK_ENHANCED_FRAMING = 334, "NvDispDPLinkEnhancedFraming",
        NV_DISP_DP_LINK_STATUS, BOOL;
    NV_DISP_DP_LINK_SCRAMBLE_ENABLE = 335, "NvDispDPLinkScrambleEnable",
        NV_DISP_DP_LINK_STATUS, BOOL;
    NV_DISP_DP_LINK_ACTIVE_POLARITY = 336, "NvDispDPLinkActivePolarity",
        NV_DISP_DP_LINK_STATUS, U32;
    NV_DISP_DP_LINK_ACTIVE_COUNT = 337, "NvDispDPLinkActiveCount", NV_DISP_DP_LINK_STATUS, U32;
    NV_DISP_DP_LINK_TU_SIZE = 338, "NvDispDPLinkTUSize", NV_DISP_DP_LINK_STATUS, U32;
    NV_DISP_DP_LINK_ACTIVE_FRAC = 339, "NvDispDPLinkActiveFrac", NV_DISP_DP_LINK_STATUS, U32;
    NV_DISP_DP_LINK_WATERMARK = 340, "NvDispDPLinkWatermark", NV_DISP_DP_LINK_STATUS, U32;
    NV_DISP_DP_LINK_H_BLANK = 341, "NvDispDPLinkHBlank", NV_DISP_DP_LINK_STATUS, U32;
    NV_DISP_DP_LINK_V_BLANK = 342, "NvDispDPLinkVBlank", NV_DISP_DP_LINK_STATUS, U32;
    NV_DISP_DP_LINK_ONLY_ENHANCED_FRAMING = 343, "NvDispDPLinkOnlyEnhancedFraming",
        NV_DISP_DP_LINK_STATUS, BOOL;
    NV_DISP_DP_LINK_ONLY_EDP_CAP = 344, "NvDispDPLinkOnlyEdpCap", NV_DISP_DP_LINK_STATUS, BOOL;
    NV_DISP_DP_LINK_SUPPORT_FAST_LT = 345, "NvDispDPLinkSupportFastLT",
        NV_DISP_DP_LINK_STATUS, BOOL;
    NV_DISP_DP_LINK_LT_DATA_VALID = 346, "NvDispDPLinkLTDataValid", NV_DISP_DP_LINK_STATUS, BOOL;
    NV_DISP_DP_LINK_TSP3_SUPPORT = 347, "NvDispDPLinkTsp3Support", NV_DISP_DP_LINK_STATUS, BOOL;
    NV_DISP_DP_LINK_AUX_INTERVAL = 348, "NvDispDPLinkAuxInterval", NV_DISP_DP_LINK_STATUS, U8;
    NV_DISP_HDCP_CREATED = 349, "NvDispHdcpCreated", NV_DISP_DP_HDCP_INFO, BOOL;
    NV_DISP_HDCP_USER_REQUEST = 350, "NvDispHdcpUserRequest", NV_DISP_DP_HDCP_INFO, BOOL;
    NV_DISP_HDCP_PLUGGED = 351, "NvDispHdcpPlugged", NV_DISP_DP_HDCP_INFO, BOOL;
    NV_DISP_HDCP_STATE = 352, "NvDispHdcpState", NV_DISP_DP_HDCP_INFO, U32;
    NV_DISP_HDCP_FAIL_COUNT = 353, "NvDispHdcpFailCount", NV_DISP_DP_HDCP_INFO, I32;
    NV_DISP_HDCP_HDCP22 = 354, "NvDispHdcpHdcp22", NV_DISP_DP_HDCP_INFO, I8;
    NV_DISP_HDCP_MAX_RETRY = 355, "NvDispHdcpMaxRetry", NV_DISP_DP_HDCP_INFO, U8;
    NV_DISP_HDCP_HPD = 356, "NvDispHdcpHpd", NV_DISP_DP_HDCP_INFO, U8;
    NV_DISP_HDCP_REPEATER = 357, "NvDispHdcpRepeater", NV_DISP_DP_HDCP_INFO, U8;
    NV_DISP_CEC_RX_BUF = 358, "NvDispCecRxBuf", NV_DISP_DP_AUX_CEC_INFO, U8_ARRAY;
    NV_DISP_CEC_RX_LENGTH = 359, "NvDispCecRxLength", NV_DISP_DP_AUX_CEC_INFO, I32;
    NV_DISP_CEC_TX_BUF = 360, "NvDispCecTxBuf", NV_DISP_DP_AUX_CEC_INFO, U8_ARRAY;
    NV_DISP_CEC_TX_LENGTH = 361, "NvDispCecTxLength", NV_DISP_DP_AUX_CEC_INFO, I32;
    NV_DISP_CEC_TX_RET = 362, "NvDispCecTxRet", NV_DISP_DP_AUX_CEC_INFO, I32;
    NV_DISP_CEC_STATE = 363, "NvDispCecState", NV_DISP_DP_AUX_CEC_INFO, U32;
    NV_DISP_CEC_TX_INFO = 364, "NvDispCecTxInfo", NV_DISP_DP_AUX_CEC_INFO, U8;
    NV_DISP_CEC_RX_INFO = 365, "NvDispCecRxInfo", NV_DISP_DP_AUX_CEC_INFO, U8;
    NV_DISP_DC_INDEX = 366, "NvDispDCIndex", NV_DISP_DC_INFO, U32;
    NV_DISP_DC_INITIALIZE = 367, "NvDispDCInitialize", NV_DISP_DC_INFO, BOOL;
    NV_DISP_DC_CLOCK = 368, "NvDispDCClock", NV_DISP_DC_INFO, BOOL;
    NV_DISP_DC_FREQUENCY = 369, "NvDispDCFrequency", NV_DISP_DC_INFO, U32;
    NV_DISP_DC_FAILED = 370, "NvDispDCFailed", NV_DISP_DC_INFO, BOOL;
    NV_DISP_DC_MODE_WIDTH = 371, "NvDispDCModeWidth", NV_DISP_DC_INFO, I32;
    NV_DISP_DC_MODE_HEIGHT = 372, "NvDispDCModeHeight", NV_DISP_DC_INFO, I32;
    NV_DISP_DC_MODE_BPP = 373, "NvDispDCModeBpp", NV_DISP_DC_INFO, U32;
    NV_DISP_DC_PANEL_FREQUENCY = 374, "NvDispDCPanelFrequency", NV_DISP_DC_INFO, U32;
    NV_DISP_DC_WIN_DIRTY = 375, "NvDispDCWinDirty", NV_DISP_DC_INFO, U32;
    NV_DISP_DC_WIN_ENABLE = 376, "NvDispDCWinEnable", NV_DISP_DC_INFO, U32;
    NV_DISP_DC_VRR = 377, "NvDispDCVrr", NV_DISP_DC_INFO, BOOL;
    NV_DISP_DC_PANEL_INITIALIZE = 378, "NvDispDCPanelInitialize", NV_DISP_DC_INFO, BOOL;
    NV_DISP_DSI_DATA_FORMAT = 379, "NvDispDsiDataFormat", NV_DISP_DSI_INFO, U32;
    NV_DISP_DSI_VIDEO_MODE = 380, "NvDispDsiVideoMode", NV_DISP_DSI_INFO, U32;
    NV_DISP_DSI_REFRESH_RATE = 381, "NvDispDsiRefreshRate", NV_DISP_DSI_INFO, U32;
    NV_DISP_DSI_LP_CMD_MODE_FREQUENCY = 382, "NvDispDsiLpCmdModeFrequency", NV_DISP_DSI_INFO, U32;
    NV_DISP_DSI_HS_CMD_MODE_FREQUENCY = 383, "NvDispDsiHsCmdModeFrequency", NV_DISP_DSI_INFO, U32;
    NV_DISP_DSI_PANEL_RESET_TIMEOUT = 384, "NvDispDsiPanelResetTimeout", NV_DISP_DSI_INFO, U32;
    NV_DISP_DSI_PHY_FREQUENCY = 385, "NvDispDsiPhyFrequency", NV_DISP_DSI_INFO, U32;
    NV_DISP_DSI_FREQUENCY = 386, "NvDispDsiFrequency", NV_DISP_DSI_INFO, U32;
    NV_DISP_DSI_INSTANCE = 387, "NvDispDsiInstance", NV_DISP_DSI_INFO, U32;
    NV_DISP_DC_DSI_HOST_CTRL_ENABLE = 388, "NvDispDcDsiHostCtrlEnable", NV_DISP_DSI_INFO, BOOL;
    NV_DISP_DC_DSI_INIT = 389, "NvDispDcDsiInit", NV_DISP_DSI_INFO, BOOL;
    NV_DISP_DC_DSI_ENABLE = 390, "NvDispDcDsiEnable", NV_DISP_DSI_INFO, BOOL;
    NV_DISP_DC_DSI_HS_MODE = 391, "NvDispDcDsiHsMode", NV_DISP_DSI_INFO, BOOL;
    NV_DISP_DC_DSI_VENDOR_ID = 392, "NvDispDcDsiVendorId", NV_DISP_DSI_INFO, U8_ARRAY;
    NV_DISP_DC_DSI_LCD_VENDOR_NUM = 393, "NvDispDcDsiLcdVendorNum", NV_DISP_DSI_INFO, U8;
    NV_DISP_DC_DSI_HS_CLOCK_CONTROL = 394, "NvDispDcDsiHsClockControl", NV_DISP_DSI_INFO, U32;
    NV_DISP_DC_DSI_ENABLE_HS_CLOCK_IN_LP_MODE = 395, "NvDispDcDsiEnableHsClockInLpMode",
        NV_DISP_DSI_INFO, BOOL;
    NV_DISP_DC_DSI_TE_FRAME_UPDATE = 396, "NvDispDcDsiTeFrameUpdate", NV_DISP_DSI_INFO, BOOL;
    NV_DISP_DC_DSI_GANGED_TYPE = 397, "NvDispDcDsiGangedType", NV_DISP_DSI_INFO, U32;
    NV_DISP_DC_DSI_HBP_IN_PKT_SEQ = 398, "NvDispDcDsiHbpInPktSeq", NV_DISP_DSI_INFO, BOOL;
    NV_DISP_ERR_ID = 399, "NvDispErrID", NV_DISP_ERR_ID_INFO, U32;
    NV_DISP_ERR_DATA0 = 400, "NvDispErrData0", NV_DISP_ERR_ID_INFO, U32;
    NV_DISP_ERR_DATA1 = 401, "NvDispErrData1", NV_DISP_ERR_ID_INFO, U32;
    SD_CARD_MOUNT_STATUS = 402, "SdCardMountStatus", SD_CARD_MOUNT_INFO, STRING;
    SD_CARD_MOUNT_UNEXPECTED_RESULT = 403, "SdCardMountUnexpectedResult",
        SD_CARD_MOUNT_INFO, STRING;
    NAND_TOTAL_SIZE = 404, "NANDTotalSize", NAND_FREE_SPACE_INFO, U64;
    SD_CARD_TOTAL_SIZE = 405, "SdCardTotalSize", SD_CARD_FREE_SPACE_INFO, U64;
    ELAPSED_TIME_SINCE_INITIAL_LAUNCH = 406, "ElapsedTimeSinceInitialLaunch", ERROR_INFO_AUTO, I64;
    ELAPSED_TIME_SINCE_POWER_ON = 407, "ElapsedTimeSincePowerOn", ERROR_INFO_AUTO, I64;
    ELAPSED_TIME_SINCE_LAST_AWAKE = 408, "ElapsedTimeSinceLastAwake", ERROR_INFO_AUTO, I64;
    OCCURRENCE_TICK = 409, "OccurrenceTick", ERROR_INFO_AUTO, I64;
    RETAIL_INTERACTIVE_DISPLAY_FLAG = 410, "RetailInteractiveDisplayFlag", SYSTEM_CONFIG_INFO, BOOL;
    FAT_FS_ERROR = 411, "FatFsError", FS_PROXY_ERROR_INFO, I32;
    FAT_FS_EXTRA_ERROR = 412, "FatFsExtraError", FS_PROXY_ERROR_INFO, I32;
    FAT_FS_ERROR_DRIVE = 413, "FatFsErrorDrive", FS_PROXY_ERROR_INFO, I32;
    FAT_FS_ERROR_NAME = 414, "FatFsErrorName", FS_PROXY_ERROR_INFO, STRING;
    MONITOR_MANUFACTURE_CODE = 415, "MonitorManufactureCode", MONITOR_CAPABILITY, STRING;
    MONITOR_PRODUCT_CODE = 416, "MonitorProductCode", MONITOR_CAPABILITY, U16;
    MONITOR_SERIAL_NUMBER = 417, "MonitorSerialNumber", MONITOR_CAPABILITY, U32;
    MONITOR_MANUFACTURE_YEAR = 418, "MonitorManufactureYear", MONITOR_CAPABILITY, I32;
    PHYSICAL_ADDRESS = 419, "PhysicalAddress", MONITOR_CAPABILITY, U16;
    IS4K60_HZ = 420, "Is4k60Hz", MONITOR_CAPABILITY, BOOL;
    IS4K30_HZ = 421, "Is4k30Hz", MONITOR_CAPABILITY, BOOL;
    IS1080_P60_HZ = 422, "Is1080P60Hz", MONITOR_CAPABILITY, BOOL;
    IS720_P60_HZ = 423, "Is720P60Hz", MONITOR_CAPABILITY, BOOL;
    PCM_CHANNEL_MAX = 424, "PcmChannelMax", MONITOR_CAPABILITY, I32;
    CRASH_REPORT_HASH = 425, "CrashReportHash", ERROR_INFO, U8_ARRAY;
    ERROR_REPORT_SHARE_PERMISSION = 426, "ErrorReportSharePermission", SYSTEM_CONFIG_INFO, U8;
    VIDEO_CODEC_TYPE_ENUM = 427, "VideoCodecTypeEnum", MULTIMEDIA_INFO, I32;
    VIDEO_BIT_RATE = 428, "VideoBitRate", MULTIMEDIA_INFO, I32;
    VIDEO_FRAME_RATE = 429, "VideoFrameRate", MULTIMEDIA_INFO, I32;
    VIDEO_WIDTH = 430, "VideoWidth", MULTIMEDIA_INFO, I32;
    VIDEO_HEIGHT = 431, "VideoHeight", MULTIMEDIA_INFO, I32;
    AUDIO_CODEC_TYPE_ENUM = 432, "AudioCodecTypeEnum", MULTIMEDIA_INFO, I32;
    AUDIO_SAMPLE_RATE = 433, "AudioSampleRate", MULTIMEDIA_INFO, I32;
    AUDIO_CHANNEL_COUNT = 434, "AudioChannelCount", MULTIMEDIA_INFO, I32;
    AUDIO_BIT_RATE = 435, "AudioBitRate", MULTIMEDIA_INFO, I32;
    MULTIMEDIA_CONTAINER_TYPE = 436, "MultimediaContainerType", MULTIMEDIA_INFO, I32;
    MULTIMEDIA_PROFILE_TYPE = 437, "MultimediaProfileType", MULTIMEDIA_INFO, I32;
    MULTIMEDIA_LEVEL_TYPE = 438, "MultimediaLevelType", MULTIMEDIA_INFO, I32;
    MULTIMEDIA_CACHE_SIZE_ENUM = 439, "MultimediaCacheSizeEnum", MULTIMEDIA_INFO, I32;
    MULTIMEDIA_ERROR_STATUS_ENUM = 440, "MultimediaErrorStatusEnum", MULTIMEDIA_INFO, I32;
    MULTIMEDIA_ERROR_LOG = 441, "MultimediaErrorLog", MULTIMEDIA_INFO, U8_ARRAY;
    SERVER_FQDN = 442, "ServerFqdn", ERROR_INFO, STRING;
    SERVER_IP_ADDRESS = 443, "ServerIpAddress", ERROR_INFO, STRING;
    TEST_STRING_ENCRYPT = 444, "TestStringEncrypt", TEST, STRING, encrypted;
    TEST_U8_ARRAY_ENCRYPT = 445, "TestU8ArrayEncrypt", TEST, U8_ARRAY, encrypted;
    TEST_U32_ARRAY_ENCRYPT = 446, "TestU32ArrayEncrypt", TEST, U32_ARRAY, encrypted;
    TEST_U64_ARRAY_ENCRYPT = 447, "TestU64ArrayEncrypt", TEST, U64_ARRAY, encrypted;
    TEST_I32_ARRAY_ENCRYPT = 448, "TestI32ArrayEncrypt", TEST, I32_ARRAY, encrypted;
    TEST_I64_ARRAY_ENCRYPT = 449, "TestI64ArrayEncrypt", TEST, I64_ARRAY, encrypted;
    CIPHER_KEY = 450, "CipherKey", ERROR_INFO_AUTO, U8_ARRAY;
    FILE_SYSTEM_PATH = 451, "FileSystemPath", ERROR_INFO, STRING, encrypted;
    WEB_MEDIA_PLAYER_OPEN_URL = 452, "WebMediaPlayerOpenUrl", ERROR_INFO, STRING, encrypted;
    WEB_MEDIA_PLAYER_LAST_SOCKET_ERRORS = 453, "WebMediaPlayerLastSocketErrors",
        ERROR_INFO, I32_ARRAY;
    UNKNOWN_CONTROLLER_COUNT = 454, "UnknownControllerCount", CONNECTED_CONTROLLER_INFO, U8;
    ATTACHED_CONTROLLER_COUNT = 455, "AttachedControllerCount", CONNECTED_CONTROLLER_INFO, U8;
    BLUETOOTH_CONTROLLER_COUNT = 456, "BluetoothControllerCount", CONNECTED_CONTROLLER_INFO, U8;
    USB_CONTROLLER_COUNT = 457, "UsbControllerCount", CONNECTED_CONTROLLER_INFO, U8;
    CONTROLLER_TYPE_LIST = 458, "ControllerTypeList", CONNECTED_CONTROLLER_INFO, U8_ARRAY;
    CONTROLLER_INTERFACE_LIST = 459, "ControllerInterfaceList", CONNECTED_CONTROLLER_INFO, U8_ARRAY;
    CONTROLLER_STYLE_LIST_DEPRECATED = 460, "ControllerStyleListDeprecated",
        CONNECTED_CONTROLLER_INFO, U8_ARRAY;
    FS_POOLED_BUFFER_PEAK_FREE_SIZE = 461, "FsPooledBufferPeakFreeSize", FS_MEMORY_INFO, U64;
    FS_POOLED_BUFFER_RETRIED_COUNT = 462, "FsPooledBufferRetriedCount", FS_MEMORY_INFO, U64;
    FS_POOLED_BUFFER_REDUCE_ALLOCATION_COUNT = 463, "FsPooledBufferReduceAllocationCount",
        FS_MEMORY_INFO, U64;
    FS_BUFFER_MANAGER_PEAK_FREE_SIZE = 464, "FsBufferManagerPeakFreeSize", FS_MEMORY_INFO, U64;
    FS_BUFFER_MANAGER_RETRIED_COUNT = 465, "FsBufferManagerRetriedCount", FS_MEMORY_INFO, U64;
    FS_EXP_HEAP_PEAK_FREE_SIZE = 466, "FsExpHeapPeakFreeSize", FS_MEMORY_INFO, U64;
    FS_BUFFER_POOL_PEAK_FREE_SIZE = 467, "FsBufferPoolPeakFreeSize", FS_MEMORY_INFO, U64;
    FS_PATROL_READ_ALLOCATE_BUFFER_SUCCESS_COUNT = 468, "FsPatrolReadAllocateBufferSuccessCount",
        FS_MEMORY_INFO, U64;
    FS_PATROL_READ_ALLOCATE_BUFFER_FAILURE_COUNT = 469, "FsPatrolReadAllocateBufferFailureCount",
        FS_MEMORY_INFO, U64;
    STEADY_CLOCK_INTERNAL_OFFSET = 470, "SteadyClockInternalOffset", ERROR_INFO_AUTO, I64;
    STEADY_CLOCK_CURRENT_TIME_POINT_VALUE = 471, "SteadyClockCurrentTimePointValue",
        ERROR_INFO_AUTO, I64;
    USER_CLOCK_CONTEXT_OFFSET = 472, "UserClockContextOffset", CLOCK_CONTEXT_INFO, I64;
    USER_CLOCK_CONTEXT_TIME_STAMP_VALUE = 473, "UserClockContextTimeStampValue",
        CLOCK_CONTEXT_INFO, I64;
    NETWORK_CLOCK_CONTEXT_OFFSET = 474, "NetworkClockContextOffset", CLOCK_CONTEXT_INFO, I64;
    NETWORK_CLOCK_CONTEXT_TIME_STAMP_VALUE = 475, "NetworkClockContextTimeStampValue",
        CLOCK_CONTEXT_INFO, I64;
    SYSTEM_ABORT_FLAG = 476, "SystemAbortFlag", ERROR_INFO, BOOL;
    APPLICATION_ABORT_FLAG = 477, "ApplicationAbortFlag", ERROR_INFO, BOOL;
    NIFM_ERROR_CODE = 478, "NifmErrorCode", CONNECTION_STATUS_INFO, STRING;
    LCS_APPLICATION_ID = 479, "LcsApplicationId", ERROR_INFO, STRING;
    LCS_CONTENT_META_KEY_ID_LIST = 480, "LcsContentMetaKeyIdList", ERROR_INFO, U64_ARRAY;
    LCS_CONTENT_META_KEY_VERSION_LIST = 481, "LcsContentMetaKeyVersionList", ERROR_INFO, U32_ARRAY;
    LCS_CONTENT_META_KEY_TYPE_LIST = 482, "LcsContentMetaKeyTypeList", ERROR_INFO, U8_ARRAY;
    LCS_CONTENT_META_KEY_INSTALL_TYPE_LIST = 483, "LcsContentMetaKeyInstallTypeList",
        ERROR_INFO, U8_ARRAY;
    LCS_SENDER_FLAG = 484, "LcsSenderFlag", ERROR_INFO, BOOL;
    LCS_APPLICATION_REQUEST_FLAG = 485, "LcsApplicationRequestFlag", ERROR_INFO, BOOL;
    LCS_HAS_EX_FAT_DRIVER_FLAG = 486, "LcsHasExFatDriverFlag", ERROR_INFO, BOOL;
    LCS_IP_ADDRESS = 487, "LcsIpAddress", ERROR_INFO, U32;
    ACP_STARTUP_USER_ACCOUNT = 488, "AcpStartupUserAccount", ACP_USER_ACCOUNT_SETTINGS_INFO, U8;
    ACP_AOC_REGISTRATION_TYPE = 489, "AcpAocRegistrationType", ACP_AOC_SETTINGS_INFO, U8;
    ACP_ATTRIBUTE_FLAG = 490, "AcpAttributeFlag", ACP_GENERAL_SETTINGS_INFO, U32;
    ACP_SUPPORTED_LANGUAGE_FLAG = 491, "AcpSupportedLanguageFlag", ACP_GENERAL_SETTINGS_INFO, U32;
    ACP_PARENTAL_CONTROL_FLAG = 492, "AcpParentalControlFlag", ACP_GENERAL_SETTINGS_INFO, U32;
    ACP_SCREEN_SHOT = 493, "AcpScreenShot", ACP_GENERAL_SETTINGS_INFO, U8;
    ACP_VIDEO_CAPTURE = 494, "AcpVideoCapture", ACP_GENERAL_SETTINGS_INFO, U8;
    ACP_DATA_LOSS_CONFIRMATION = 495, "AcpDataLossConfirmation", ACP_GENERAL_SETTINGS_INFO, U8;
    ACP_PLAY_LOG_POLICY = 496, "AcpPlayLogPolicy", ACP_PLAY_LOG_SETTINGS_INFO, U8;
    ACP_PRESENCE_GROUP_ID = 497, "AcpPresenceGroupId", ACP_GENERAL_SETTINGS_INFO, U64;
    ACP_RATING_AGE = 498, "AcpRatingAge", ACP_RATING_SETTINGS_INFO, I8_ARRAY;
    ACP_AOC_BASE_ID = 499, "AcpAocBaseId", ACP_AOC_SETTINGS_INFO, U64;
    ACP_SAVE_DATA_OWNER_ID = 500, "AcpSaveDataOwnerId", ACP_STORAGE_SETTINGS_INFO, U64;
    ACP_USER_ACCOUNT_SAVE_DATA_SIZE = 501, "AcpUserAccountSaveDataSize",
        ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_USER_ACCOUNT_SAVE_DATA_JOURNAL_SIZE = 502, "AcpUserAccountSaveDataJournalSize",
        ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_DEVICE_SAVE_DATA_SIZE = 503, "AcpDeviceSaveDataSize", ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_DEVICE_SAVE_DATA_JOURNAL_SIZE = 504, "AcpDeviceSaveDataJournalSize",
        ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_BCAT_DELIVERY_CACHE_STORAGE_SIZE = 505, "AcpBcatDeliveryCacheStorageSize",
        ACP_BCAT_SETTINGS_INFO, I64;
    ACP_APPLICATION_ERROR_CODE_CATEGORY = 506, "AcpApplicationErrorCodeCategory",
        ACP_GENERAL_SETTINGS_INFO, STRING;
    ACP_LOCAL_COMMUNICATION_ID = 507, "AcpLocalCommunicationId",
        ACP_GENERAL_SETTINGS_INFO, U64_ARRAY;
    ACP_LOGO_TYPE = 508, "AcpLogoType", ACP_GENERAL_SETTINGS_INFO, U8;
    ACP_LOGO_HANDLING = 509, "AcpLogoHandling", ACP_GENERAL_SETTINGS_INFO, U8;
    ACP_RUNTIME_AOC_INSTALL = 510, "AcpRuntimeAocInstall", ACP_AOC_SETTINGS_INFO, U8;
    ACP_CRASH_REPORT = 511, "AcpCrashReport", ACP_GENERAL_SETTINGS_INFO, U8;
    ACP_HDCP = 512, "AcpHdcp", ACP_GENERAL_SETTINGS_INFO, U8;
    ACP_SEED_FOR_PSEUDO_DEVICE_ID = 513, "AcpSeedForPseudoDeviceId", ACP_GENERAL_SETTINGS_INFO, U64;
    ACP_BCAT_PASSPHRASE = 514, "AcpBcatPassphrase", ACP_BCAT_SETTINGS_INFO, STRING;
    ACP_USER_ACCOUNT_SAVE_DATA_SIZE_MAX = 515, "AcpUserAccountSaveDataSizeMax",
        ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_USER_ACCOUNT_SAVE_DATA_JOURNAL_SIZE_MAX = 516, "AcpUserAccountSaveDataJournalSizeMax",
        ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_DEVICE_SAVE_DATA_SIZE_MAX = 517, "AcpDeviceSaveDataSizeMax", ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_DEVICE_SAVE_DATA_JOURNAL_SIZE_MAX = 518, "AcpDeviceSaveDataJournalSizeMax",
        ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_TEMPORARY_STORAGE_SIZE = 519, "AcpTemporaryStorageSize", ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_CACHE_STORAGE_SIZE = 520, "AcpCacheStorageSize", ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_CACHE_STORAGE_JOURNAL_SIZE = 521, "AcpCacheStorageJournalSize",
        ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_CACHE_STORAGE_DATA_AND_JOURNAL_SIZE_MAX = 522, "AcpCacheStorageDataAndJournalSizeMax",
        ACP_STORAGE_SETTINGS_INFO, I64;
    ACP_CACHE_STORAGE_INDEX_MAX = 523, "AcpCacheStorageIndexMax", ACP_STORAGE_SETTINGS_INFO, I16;
    ACP_PLAY_LOG_QUERYABLE_APPLICATION_ID = 524, "AcpPlayLogQueryableApplicationId",
        ACP_PLAY_LOG_SETTINGS_INFO, U64_ARRAY;
    ACP_PLAY_LOG_QUERY_CAPABILITY = 525, "AcpPlayLogQueryCapability",
        ACP_PLAY_LOG_SETTINGS_INFO, U8;
    ACP_REPAIR_FLAG = 526, "AcpRepairFlag", ACP_GENERAL_SETTINGS_INFO, U8;
    RUNNING_APPLICATION_PATCH_STORAGE_LOCATION = 527, "RunningApplicationPatchStorageLocation",
        RUNNING_APPLICATION_INFO, STRING;
    RUNNING_APPLICATION_VERSION_NUMBER = 528, "RunningApplicationVersionNumber",
        RUNNING_APPLICATION_INFO, U32;
    FS_RECOVERED_BY_INVALIDATE_CACHE_COUNT = 529, "FsRecoveredByInvalidateCacheCount",
        FS_PROXY_ERROR_INFO, U32;
    FS_SAVE_DATA_INDEX_COUNT = 530, "FsSaveDataIndexCount", FS_PROXY_ERROR_INFO, U32;
    FS_BUFFER_MANAGER_PEAK_TOTAL_ALLOCATABLE_SIZE = 531, "FsBufferManagerPeakTotalAllocatableSize",
        FS_MEMORY_INFO, U64;
    MONITOR_CURRENT_WIDTH = 532, "MonitorCurrentWidth", MONITOR_SETTINGS, U16;
    MONITOR_CURRENT_HEIGHT = 533, "MonitorCurrentHeight", MONITOR_SETTINGS, U16;
    MONITOR_CURRENT_REFRESH_RATE = 534, "MonitorCurrentRefreshRate", MONITOR_SETTINGS, STRING;
    REBOOTLESS_SYSTEM_UPDATE_VERSION = 535, "RebootlessSystemUpdateVersion",
        REBOOTLESS_SYSTEM_UPDATE_VERSION_INFO, STRING;
    ENCRYPTED_EXCEPTION_INFO1 = 536, "EncryptedExceptionInfo1", ERROR_INFO, U8_ARRAY;
    ENCRYPTED_EXCEPTION_INFO2 = 537, "EncryptedExceptionInfo2", ERROR_INFO, U8_ARRAY;
    ENCRYPTED_EXCEPTION_INFO3 = 538, "EncryptedExceptionInfo3", ERROR_INFO, U8_ARRAY;
    ENCRYPTED_DYING_MESSAGE = 539, "EncryptedDyingMessage", ERROR_INFO, U8_ARRAY;
    DRAM_ID_DEPRECATED = 540, "DramIdDeprecated", POWER_CLOCK_INFO, U32;
    NIFM_CONNECTION_TEST_REDIRECT_URL = 541, "NifmConnectionTestRedirectUrl",
        NIFM_CONNECTION_TEST_INFO, STRING;
    ACP_REQUIRED_NETWORK_SERVICE_LICENSE_ON_LAUNCH_FLAG = 542,
        "AcpRequiredNetworkServiceLicenseOnLaunchFlag", ACP_USER_ACCOUNT_SETTINGS_INFO, U8;
    PCIE_PORT0_FLAGS = 543, "PciePort0Flags", PCIE_LOGGED_STATE_INFO, U32;
    PCIE_PORT0_SPEED = 544, "PciePort0Speed", PCIE_LOGGED_STATE_INFO, U8;
    PCIE_PORT0_RESET_TIME_IN_US = 545, "PciePort0ResetTimeInUs", PCIE_LOGGED_STATE_INFO, U32;
    PCIE_PORT0_IRQ_COUNT = 546, "PciePort0IrqCount", PCIE_LOGGED_STATE_INFO, U32;
    PCIE_PORT0_STATISTICS = 547, "PciePort0Statistics", PCIE_LOGGED_STATE_INFO, U32_ARRAY;
    PCIE_PORT1_FLAGS = 548, "PciePort1Flags", PCIE_LOGGED_STATE_INFO, U32;
    PCIE_PORT1_SPEED = 549, "PciePort1Speed", PCIE_LOGGED_STATE_INFO, U8;
    PCIE_PORT1_RESET_TIME_IN_US = 550, "PciePort1ResetTimeInUs", PCIE_LOGGED_STATE_INFO, U32;
    PCIE_PORT1_IRQ_COUNT = 551, "PciePort1IrqCount", PCIE_LOGGED_STATE_INFO, U32;
    PCIE_PORT1_STATISTICS = 552, "PciePort1Statistics", PCIE_LOGGED_STATE_INFO, U32_ARRAY;
    PCIE_FUNCTION0_VENDOR_ID = 553, "PcieFunction0VendorId", PCIE_LOGGED_STATE_INFO, U16;
    PCIE_FUNCTION0_DEVICE_ID = 554, "PcieFunction0DeviceId", PCIE_LOGGED_STATE_INFO, U16;
    PCIE_FUNCTION0_PM_STATE = 555, "PcieFunction0PmState", PCIE_LOGGED_STATE_INFO, U8;
    PCIE_FUNCTION0_IS_ACQUIRED = 556, "PcieFunction0IsAcquired", PCIE_LOGGED_STATE_INFO, BOOL;
    PCIE_FUNCTION1_VENDOR_ID = 557, "PcieFunction1VendorId", PCIE_LOGGED_STATE_INFO, U16;
    PCIE_FUNCTION1_DEVICE_ID = 558, "PcieFunction1DeviceId", PCIE_LOGGED_STATE_INFO, U16;
    PCIE_FUNCTION1_PM_STATE = 559, "PcieFunction1PmState", PCIE_LOGGED_STATE_INFO, U8;
    PCIE_FUNCTION1_IS_ACQUIRED = 560, "PcieFunction1IsAcquired", PCIE_LOGGED_STATE_INFO, BOOL;
    PCIE_GLOBAL_ROOT_COMPLEX_STATISTICS = 561, "PcieGlobalRootComplexStatistics",
        PCIE_LOGGED_STATE_INFO, U32_ARRAY;
    PCIE_PLL_RESISTOR_CALIBRATION_VALUE = 562, "PciePllResistorCalibrationValue",
        PCIE_LOGGED_STATE_INFO, U8;
    CERTIFICATE_REQUESTED_HOST_NAME = 563, "CertificateRequestedHostName",
        NETWORK_SECURITY_CERTIFICATE_INFO, STRING;
    CERTIFICATE_COMMON_NAME = 564, "CertificateCommonName",
        NETWORK_SECURITY_CERTIFICATE_INFO, STRING;
    CERTIFICATE_SAN_COUNT = 565, "CertificateSANCount", NETWORK_SECURITY_CERTIFICATE_INFO, U32;
    CERTIFICATE_SA_NS = 566, "CertificateSANs", NETWORK_SECURITY_CERTIFICATE_INFO, STRING;
    FS_BUFFER_POOL_MAX_ALLOCATE_SIZE = 567, "FsBufferPoolMaxAllocateSize", FS_MEMORY_INFO, U64;
    CERTIFICATE_ISSUER_NAME = 568, "CertificateIssuerName",
        NETWORK_SECURITY_CERTIFICATE_INFO, STRING;
    APPLICATION_ALIVE_TIME = 569, "ApplicationAliveTime", ERROR_INFO_AUTO, I64;
    APPLICATION_IN_FOCUS_TIME = 570, "ApplicationInFocusTime", ERROR_INFO_AUTO, I64;
    APPLICATION_OUT_OF_FOCUS_TIME = 571, "ApplicationOutOfFocusTime", ERROR_INFO_AUTO, I64;
    APPLICATION_BACKGROUND_FOCUS_TIME = 572, "ApplicationBackgroundFocusTime", ERROR_INFO_AUTO, I64;
    ACP_USER_ACCOUNT_SWITCH_LOCK = 573, "AcpUserAccountSwitchLock",
        ACP_USER_ACCOUNT_SETTINGS_INFO, U8;
    USB3_HOST_AVAILABLE_FLAG = 574, "USB3HostAvailableFlag", USB3_AVAILABLE_INFO, BOOL;
    USB3_DEVICE_AVAILABLE_FLAG = 575, "USB3DeviceAvailableFlag", USB3_AVAILABLE_INFO, BOOL;
    ACP_NEIGHBOR_DETECTION_CLIENT_CONFIGURATION_SEND_DATA_ID = 576,
        "AcpNeighborDetectionClientConfigurationSendDataId", ACP_NEIGHBOR_DETECTION_INFO, U64;
    ACP_NEIGHBOR_DETECTION_CLIENT_CONFIGURATION_RECEIVABLE_DATA_IDS = 577,
        "AcpNeighborDetectionClientConfigurationReceivableDataIds", ACP_NEIGHBOR_DETECTION_INFO, U64_ARRAY;
    ACP_STARTUP_USER_ACCOUNT_OPTION_FLAG = 578, "AcpStartupUserAccountOptionFlag",
        ACP_USER_ACCOUNT_SETTINGS_INFO, U8;
    SERVER_ERROR_CODE = 579, "ServerErrorCode", ERROR_INFO, STRING;
    APPLET_MANAGER_META_LOG_TRACE = 580, "AppletManagerMetaLogTrace", ERROR_INFO, U64_ARRAY;
    SERVER_CERTIFICATE_SERIAL_NUMBER = 581, "ServerCertificateSerialNumber",
        NETWORK_SECURITY_CERTIFICATE_INFO, STRING;
    SERVER_CERTIFICATE_PUBLIC_KEY_ALGORITHM = 582, "ServerCertificatePublicKeyAlgorithm",
        NETWORK_SECURITY_CERTIFICATE_INFO, STRING;
    SERVER_CERTIFICATE_SIGNATURE_ALGORITHM = 583, "ServerCertificateSignatureAlgorithm",
        NETWORK_SECURITY_CERTIFICATE_INFO, STRING;
    SERVER_CERTIFICATE_NOT_BEFORE = 584, "ServerCertificateNotBefore",
        NETWORK_SECURITY_CERTIFICATE_INFO, U64;
    SERVER_CERTIFICATE_NOT_AFTER = 585, "ServerCertificateNotAfter",
        NETWORK_SECURITY_CERTIFICATE_INFO, U64;
    CERTIFICATE_ALGORITHM_INFO_BITS = 586, "CertificateAlgorithmInfoBits",
        NETWORK_SECURITY_CERTIFICATE_INFO, U64;
    TLS_CONNECTION_PEER_IP_ADDRESS = 587, "TlsConnectionPeerIpAddress",
        NETWORK_SECURITY_CERTIFICATE_INFO, STRING;
    TLS_CONNECTION_LAST_HANDSHAKE_STATE = 588, "TlsConnectionLastHandshakeState",
        NETWORK_SECURITY_CERTIFICATE_INFO, U32;
    TLS_CONNECTION_INFO_BITS = 589, "TlsConnectionInfoBits", NETWORK_SECURITY_CERTIFICATE_INFO, U64;
    SSL_STATE_BITS = 590, "SslStateBits", NETWORK_SECURITY_CERTIFICATE_INFO, U64;
    SSL_PROCESS_INFO_BITS = 591, "SslProcessInfoBits", NETWORK_SECURITY_CERTIFICATE_INFO, U64;
    SSL_PROCESS_HEAP_SIZE = 592, "SslProcessHeapSize", NETWORK_SECURITY_CERTIFICATE_INFO, U32;
    SSL_BASE_ERROR_CODE = 593, "SslBaseErrorCode", NETWORK_SECURITY_CERTIFICATE_INFO, I32;
    GPU_CRASH_DUMP_SIZE = 594, "GpuCrashDumpSize", GPU_CRASH_INFO, U32;
    GPU_CRASH_DUMP = 595, "GpuCrashDump", GPU_CRASH_INFO, U8_ARRAY;
    RUNNING_APPLICATION_PROGRAM_INDEX = 596, "RunningApplicationProgramIndex",
        RUNNING_APPLICATION_INFO, U8;
    USB_TOPOLOGY = 597, "UsbTopology", USB_STATE_INFO, U8_ARRAY;
    AKAMAI_REFERENCE_ID = 598, "AkamaiReferenceId", ERROR_INFO, STRING;
    NV_HOST_ERR_ID = 599, "NvHostErrID", NV_HOST_ERR_INFO, U32;
    NV_HOST_ERR_DATA_ARRAY_U32 = 600, "NvHostErrDataArrayU32", NV_HOST_ERR_INFO, U32_ARRAY;
    HAS_SYSLOG_FLAG = 601, "HasSyslogFlag", ERROR_INFO, BOOL;
    ACP_RUNTIME_PARAMETER_DELIVERY = 602, "AcpRuntimeParameterDelivery",
        ACP_GENERAL_SETTINGS_INFO, U8;
    PLATFORM_REGION = 603, "PlatformRegion", REGION_SETTING_INFO, STRING;
    RUNNING_ULA_APPLICATION_ID = 604, "RunningUlaApplicationId", RUNNING_ULA_INFO, STRING;
    RUNNING_ULA_APPLET_ID = 605, "RunningUlaAppletId", RUNNING_ULA_INFO, U8;
    RUNNING_ULA_VERSION = 606, "RunningUlaVersion", RUNNING_ULA_INFO, U32;
    RUNNING_ULA_APPLICATION_STORAGE_LOCATION = 607, "RunningUlaApplicationStorageLocation",
        RUNNING_ULA_INFO, STRING;
    RUNNING_ULA_PATCH_STORAGE_LOCATION = 608, "RunningUlaPatchStorageLocation",
        RUNNING_ULA_INFO, STRING;
    NAND_TOTAL_SIZE_OF_SYSTEM = 609, "NANDTotalSizeOfSystem", NAND_FREE_SPACE_INFO, U64;
    NAND_FREE_SPACE_OF_SYSTEM = 610, "NANDFreeSpaceOfSystem", NAND_FREE_SPACE_INFO, U64;
    ACCESS_POINT_SSID_AS_HEX = 611, "AccessPointSSIDAsHex", ACCESS_POINT_INFO, STRING;
    PANEL_VENDOR_ID = 612, "PanelVendorId", INTERNAL_PANEL_INFO, U8;
    PANEL_REVISION_ID = 613, "PanelRevisionId", INTERNAL_PANEL_INFO, U8;
    PANEL_MODEL_ID = 614, "PanelModelId", INTERNAL_PANEL_INFO, U8;
    ERROR_CONTEXT = 615, "ErrorContext", ERROR_INFO_AUTO, U8_ARRAY;
    ERROR_CONTEXT_SIZE = 616, "ErrorContextSize", ERROR_INFO_AUTO, U64;
    ERROR_CONTEXT_TOTAL_SIZE = 617, "ErrorContextTotalSize", ERROR_INFO_AUTO, U64;
    SYSTEM_PHYSICAL_MEMORY_LIMIT = 618, "SystemPhysicalMemoryLimit", ERROR_INFO_AUTO, I64;
    SYSTEM_THREAD_COUNT_LIMIT = 619, "SystemThreadCountLimit", ERROR_INFO_AUTO, I64;
    SYSTEM_EVENT_COUNT_LIMIT = 620, "SystemEventCountLimit", ERROR_INFO_AUTO, I64;
    SYSTEM_TRANSFER_MEMORY_COUNT_LIMIT = 621, "SystemTransferMemoryCountLimit",
        ERROR_INFO_AUTO, I64;
    SYSTEM_SESSION_COUNT_LIMIT = 622, "SystemSessionCountLimit", ERROR_INFO_AUTO, I64;
    SYSTEM_PHYSICAL_MEMORY_PEAK = 623, "SystemPhysicalMemoryPeak", ERROR_INFO_AUTO, I64;
    SYSTEM_THREAD_COUNT_PEAK = 624, "SystemThreadCountPeak", ERROR_INFO_AUTO, I64;
    SYSTEM_EVENT_COUNT_PEAK = 625, "SystemEventCountPeak", ERROR_INFO_AUTO, I64;
    SYSTEM_TRANSFER_MEMORY_COUNT_PEAK = 626, "SystemTransferMemoryCountPeak", ERROR_INFO_AUTO, I64;
    SYSTEM_SESSION_COUNT_PEAK = 627, "SystemSessionCountPeak", ERROR_INFO_AUTO, I64;
    GPU_CRASH_HASH = 628, "GpuCrashHash", GPU_CRASH_INFO, U8_ARRAY;
    TOUCH_SCREEN_PANEL_GPIO_VALUE = 629, "TouchScreenPanelGpioValue", TOUCH_SCREEN_INFO, U8;
    BROWSER_CERTIFICATE_HOST_NAME = 630, "BrowserCertificateHostName", ERROR_INFO, STRING;
    BROWSER_CERTIFICATE_COMMON_NAME = 631, "BrowserCertificateCommonName", ERROR_INFO, STRING;
    BROWSER_CERTIFICATE_ORGANIZATIONAL_UNIT_NAME = 632, "BrowserCertificateOrganizationalUnitName",
        ERROR_INFO, STRING;
    FS_POOLED_BUFFER_FAILED_IDEAL_ALLOCATION_COUNT_ON_ASYNC_ACCESS = 633,
        "FsPooledBufferFailedIdealAllocationCountOnAsyncAccess", FS_MEMORY_INFO, U64;
    AUDIO_OUTPUT_TARGET = 634, "AudioOutputTarget", AUDIO_DEVICE_INFO, U8;
    AUDIO_OUTPUT_CHANNEL_COUNT = 635, "AudioOutputChannelCount", AUDIO_DEVICE_INFO, U8;
    APPLET_TOTAL_ACTIVE_TIME = 636, "AppletTotalActiveTime", ERROR_INFO_AUTO, I64;
    WAKE_COUNT = 637, "WakeCount", ABNORMAL_WAKE_INFO, U32;
    PREDOMINANT_WAKE_REASON = 638, "PredominantWakeReason", ABNORMAL_WAKE_INFO, U32;
    EDID_EXTENSION_BLOCK2 = 639, "EdidExtensionBlock2", EDID_INFO, U8_ARRAY;
    EDID_EXTENSION_BLOCK3 = 640, "EdidExtensionBlock3", EDID_INFO, U8_ARRAY;
    LUMEN_REQUEST_ID = 641, "LumenRequestId", ERROR_INFO, STRING;
    LLNW_LLID = 642, "LlnwLlid", ERROR_INFO, STRING;
    SUPPORTING_LIMITED_APPLICATION_LICENSES = 643, "SupportingLimitedApplicationLicenses",
        RUNNING_APPLICATION_INFO, U32;
    RUNTIME_LIMITED_APPLICATION_LICENSE_UPGRADE = 644, "RuntimeLimitedApplicationLicenseUpgrade",
        RUNNING_APPLICATION_INFO, U8;
    SERVICE_PROFILE_REVISION_KEY = 645, "ServiceProfileRevisionKey", SERVICE_PROFILE_INFO, U64;
    BLUETOOTH_AUDIO_CONNECTION_COUNT_DEPRECATED = 646, "BluetoothAudioConnectionCountDeprecated",
        BLUETOOTH_AUDIO_INFO_DEPRECATED, U8;
    BLUETOOTH_HID_PAIRING_INFO_COUNT_DEPRECATED = 647, "BluetoothHidPairingInfoCountDeprecated",
        BLUETOOTH_PAIRING_COUNT_INFO, U8;
    BLUETOOTH_AUDIO_PAIRING_INFO_COUNT_DEPRECATED = 648, "BluetoothAudioPairingInfoCountDeprecated",
        BLUETOOTH_PAIRING_COUNT_INFO, U8;
    BLUETOOTH_LE_PAIRING_INFO_COUNT_DEPRECATED = 649, "BluetoothLePairingInfoCountDeprecated",
        BLUETOOTH_PAIRING_COUNT_INFO, U8;
    FAT_FS_BIS_SYSTEM_FILE_PEAK_OPEN_COUNT = 650, "FatFsBisSystemFilePeakOpenCount",
        FS_PROXY_ERROR_INFO, U16;
    FAT_FS_BIS_SYSTEM_DIRECTORY_PEAK_OPEN_COUNT = 651, "FatFsBisSystemDirectoryPeakOpenCount",
        FS_PROXY_ERROR_INFO, U16;
    FAT_FS_BIS_USER_FILE_PEAK_OPEN_COUNT = 652, "FatFsBisUserFilePeakOpenCount",
        FS_PROXY_ERROR_INFO, U16;
    FAT_FS_BIS_USER_DIRECTORY_PEAK_OPEN_COUNT = 653, "FatFsBisUserDirectoryPeakOpenCount",
        FS_PROXY_ERROR_INFO, U16;
    FAT_FS_SD_CARD_FILE_PEAK_OPEN_COUNT = 654, "FatFsSdCardFilePeakOpenCount",
        FS_PROXY_ERROR_INFO, U16;
    FAT_FS_SD_CARD_DIRECTORY_PEAK_OPEN_COUNT = 655, "FatFsSdCardDirectoryPeakOpenCount",
        FS_PROXY_ERROR_INFO, U16;
    SSL_ALERT_INFO = 656, "SslAlertInfo", NETWORK_SECURITY_CERTIFICATE_INFO, U8_ARRAY;
    SSL_VERSION_INFO = 657, "SslVersionInfo", NETWORK_SECURITY_CERTIFICATE_INFO, U8_ARRAY;
    FAT_FS_BIS_SYSTEM_UNIQUE_FILE_ENTRY_PEAK_OPEN_COUNT = 658,
        "FatFsBisSystemUniqueFileEntryPeakOpenCount", FS_PROXY_ERROR_INFO, U16;
    FAT_FS_BIS_SYSTEM_UNIQUE_DIRECTORY_ENTRY_PEAK_OPEN_COUNT = 659,
        "FatFsBisSystemUniqueDirectoryEntryPeakOpenCount", FS_PROXY_ERROR_INFO, U16;
    FAT_FS_BIS_USER_UNIQUE_FILE_ENTRY_PEAK_OPEN_COUNT = 660,
        "FatFsBisUserUniqueFileEntryPeakOpenCount", FS_PROXY_ERROR_INFO, U16;
    FAT_FS_BIS_USER_UNIQUE_DIRECTORY_ENTRY_PEAK_OPEN_COUNT = 661,
        "FatFsBisUserUniqueDirectoryEntryPeakOpenCount", FS_PROXY_ERROR_INFO, U16;
    FAT_FS_SD_CARD_UNIQUE_FILE_ENTRY_PEAK_OPEN_COUNT = 662,
        "FatFsSdCardUniqueFileEntryPeakOpenCount", FS_PROXY_ERROR_INFO, U16;
    FAT_FS_SD_CARD_UNIQUE_DIRECTORY_ENTRY_PEAK_OPEN_COUNT = 663,
        "FatFsSdCardUniqueDirectoryEntryPeakOpenCount", FS_PROXY_ERROR_INFO, U16;
    SERVER_ERROR_IS_RETRYABLE = 664, "ServerErrorIsRetryable", ERROR_INFO, BOOL;
    FS_DEEP_RETRY_START_COUNT = 665, "FsDeepRetryStartCount", FS_PROXY_ERROR_INFO2, U32;
    FS_UNRECOVERABLE_BY_GAME_CARD_ACCESS_FAILED_COUNT = 666,
        "FsUnrecoverableByGameCardAccessFailedCount", FS_PROXY_ERROR_INFO2, U32;
    BUILT_IN_WIRELESS_OUI = 667, "BuiltInWirelessOUI", BUILT_IN_WIRELESS_OUI_INFO, STRING;
    WIRELESS_APOUI = 668, "WirelessAPOUI", WIRELESS_APOUI_INFO, STRING;
    ETHERNET_ADAPTER_OUI = 669, "EthernetAdapterOUI", ETHERNET_ADAPTER_OUI_INFO, STRING;
    FAT_FS_BIS_SYSTEM_FAT_SAFE_CONTROL_RESULT = 670, "FatFsBisSystemFatSafeControlResult",
        FS_PROXY_ERROR_INFO2, U8;
    FAT_FS_BIS_SYSTEM_FAT_ERROR_NUMBER = 671, "FatFsBisSystemFatErrorNumber",
        FS_PROXY_ERROR_INFO2, I32;
    FAT_FS_BIS_SYSTEM_FAT_SAFE_ERROR_NUMBER = 672, "FatFsBisSystemFatSafeErrorNumber",
        FS_PROXY_ERROR_INFO2, I32;
    FAT_FS_BIS_USER_FAT_SAFE_CONTROL_RESULT = 673, "FatFsBisUserFatSafeControlResult",
        FS_PROXY_ERROR_INFO2, U8;
    FAT_FS_BIS_USER_FAT_ERROR_NUMBER = 674, "FatFsBisUserFatErrorNumber", FS_PROXY_ERROR_INFO2, I32;
    FAT_FS_BIS_USER_FAT_SAFE_ERROR_NUMBER = 675, "FatFsBisUserFatSafeErrorNumber",
        FS_PROXY_ERROR_INFO2, I32;
    GPU_CRASH_DUMP2 = 676, "GpuCrashDump2", GPU_CRASH_INFO, U8_ARRAY;
    NAND_TYPE_DEPRECATED = 677, "NANDTypeDeprecated", NAND_TYPE_INFO_DEPRECATED, U8_ARRAY;
    MICRO_SD_TYPE = 678, "MicroSDType", MICRO_SD_TYPE_INFO, U8_ARRAY;
    GAME_CARD_LAST_DEACTIVATE_REASON_RESULT = 679, "GameCardLastDeactivateReasonResult",
        GAME_CARD_ERROR_INFO, U32;
    GAME_CARD_LAST_DEACTIVATE_REASON = 680, "GameCardLastDeactivateReason",
        GAME_CARD_ERROR_INFO, U8;
    INVALID_ERROR_CODE = 681, "InvalidErrorCode", ERROR_INFO, STRING;
    APPLET_ID = 682, "AppletId", APPLICATION_INFO, I32;
    PREV_REPORT_IDENTIFIER = 683, "PrevReportIdentifier", ERROR_INFO_AUTO, STRING;
    SYSLOG_STARTUP_TIME_BASE = 684, "SyslogStartupTimeBase", ERROR_INFO_AUTO, I64;
    NXDMP_IS_ATTACHED = 685, "NxdmpIsAttached", ERROR_INFO_AUTO, BOOL;
    SCREENSHOT_IS_ATTACHED = 686, "ScreenshotIsAttached", ERROR_INFO_AUTO, BOOL;
    SYSLOG_IS_ATTACHED = 687, "SyslogIsAttached", ERROR_INFO_AUTO, BOOL;
    SAVE_SYSLOG_RESULT = 688, "SaveSyslogResult", ERROR_INFO_AUTO, U32;
    ENCRYPTION_KEY_GENERATION = 689, "EncryptionKeyGeneration", ERROR_INFO, I32;
    FS_BUFFER_MANAGER_NON_BLOCKING_RETRIED_COUNT = 690, "FsBufferManagerNonBlockingRetriedCount",
        FS_MEMORY_INFO, U64;
    FS_POOLED_BUFFER_NON_BLOCKING_RETRIED_COUNT = 691, "FsPooledBufferNonBlockingRetriedCount",
        FS_MEMORY_INFO, U64;
    LAST_CONNECTION_TEST_DOWNLOAD_SPEED64 = 692, "LastConnectionTestDownloadSpeed64",
        CONNECTION_INFO, U64;
    LAST_CONNECTION_TEST_UPLOAD_SPEED64 = 693, "LastConnectionTestUploadSpeed64",
        CONNECTION_INFO, U64;
    ENCRYPTION_KEY_V1 = 694, "EncryptionKeyV1", ERROR_INFO, U8_ARRAY;
    GPU_CRASH_DUMP_ATTACHMENT_ID = 695, "GpuCrashDumpAttachmentId", GPU_CRASH_INFO, U8_ARRAY;
    GPU_CRASH_DUMP_IS_ATTACHED = 696, "GpuCrashDumpIsAttached", ERROR_INFO_AUTO, BOOL;
    CALLER_IDENTIFIER = 697, "CallerIdentifier", ERROR_INFO, U64;
    WLAN_MAIN_STATE = 698, "WlanMainState", WLAN_INFO, U8;
    WLAN_SUB_STATE = 699, "WlanSubState", WLAN_INFO, U8;
    ADSP_SYSLOG_IS_ATTACHED = 702, "AdspSyslogIsAttached", ERROR_INFO_AUTO, BOOL;
    LAST_HALF_AWAKE_TIME = 703, "LastHalfAwakeTime", HALF_AWAKE_STATE_INFO, I64;
    LAST_HALF_AWAKE_TIME_AFTER_BACKGROUND_TASK_DONE = 704,
        "LastHalfAwakeTimeAfterBackgroundTaskDone", HALF_AWAKE_STATE_INFO, I64;
    LAST_HALF_AWAKE_TIME_AFTER_STATE_UNLOCKED = 705, "LastHalfAwakeTimeAfterStateUnlocked",
        HALF_AWAKE_STATE_INFO, I64;
    LAST_HALF_AWAKE_POWER_STATE_MESSAGE = 706, "LastHalfAwakePowerStateMessage",
        HALF_AWAKE_STATE_INFO, I32;
    FASTLY_REQUEST_ID = 707, "FastlyRequestId", ERROR_INFO, STRING;
    CLOUDFLARE_CF_RAY = 708, "CloudflareCfRay", ERROR_INFO, STRING;
    WLAN_COMMAND_EVENT_HISTORY = 709, "WlanCommandEventHistory", WLAN_INFO, U8_ARRAY;
    FS_SAVE_DATA_ATTRIBUTE_CHECK_FAILURE_COUNT = 710, "FsSaveDataAttributeCheckFailureCount",
        FS_PROXY_ERROR_INFO2, U8;
    PCTL_IS_RESTRICTION_ENABLED = 711, "PctlIsRestrictionEnabled", PCTL_SETTING_INFO, BOOL;
    PCTL_IS_PAIRING_ACTIVE = 712, "PctlIsPairingActive", PCTL_SETTING_INFO, BOOL;
    PCTL_SAFETY_LEVEL = 713, "PctlSafetyLevel", PCTL_SETTING_INFO, U8;
    PCTL_RATING_AGE = 714, "PctlRatingAge", PCTL_SETTING_INFO, U8;
    PCTL_RATING_ORGANIZATION = 715, "PctlRatingOrganization", PCTL_SETTING_INFO, U8;
    PCTL_IS_SNS_POST_RESTRICTED = 716, "PctlIsSnsPostRestricted", PCTL_SETTING_INFO, BOOL;
    PCTL_IS_FREE_COMMUNICATION_RESTRICTED_BY_DEFAULT = 717,
        "PctlIsFreeCommunicationRestrictedByDefault", PCTL_SETTING_INFO, BOOL;
    PCTL_IS_STEREO_VISION_RESTRICTED = 718, "PctlIsStereoVisionRestricted", PCTL_SETTING_INFO, BOOL;
    PCTL_RESTRICTED_FREE_COMMUNICATION_APPLICATION_ID_LIST = 719,
        "PctlRestrictedFreeCommunicationApplicationIdList", PCTL_SETTING_INFO, U64_ARRAY;
    PCTL_EXEMPT_APPLICATION_ID_LIST = 720, "PctlExemptApplicationIdList",
        PCTL_SETTING_INFO, U64_ARRAY;
    GAME_CARD_LOG_ENCRYPTION_KEY_INDEX = 721, "GameCardLogEncryptionKeyIndex",
        GAME_CARD_LOG_INFO, U32;
    GAME_CARD_LOG_ENCRYPTED_KEY = 722, "GameCardLogEncryptedKey", GAME_CARD_LOG_INFO, U8_ARRAY;
    GAME_CARD_ASIC_HANDLER_LOG_LENGTH = 723, "GameCardAsicHandlerLogLength",
        GAME_CARD_LOG_INFO, U32;
    GAME_CARD_WORKER_LOG_LENGTH = 724, "GameCardWorkerLogLength", GAME_CARD_LOG_INFO, U32;
    GAME_CARD_ASIC_HANDLER_LOG_TIME_STAMP = 725, "GameCardAsicHandlerLogTimeStamp",
        GAME_CARD_LOG_INFO, I64;
    GAME_CARD_WORKER_LOG_TIME_STAMP = 726, "GameCardWorkerLogTimeStamp", GAME_CARD_LOG_INFO, I64;
    GAME_CARD_ENCRYPTED_ASIC_HANDLER_LOG = 727, "GameCardEncryptedAsicHandlerLog",
        GAME_CARD_LOG_INFO, U8_ARRAY;
    GAME_CARD_ENCRYPTED_WORKER_LOG = 728, "GameCardEncryptedWorkerLog",
        GAME_CARD_LOG_INFO, U8_ARRAY;
    WLAN_IOCTL_ERRNO = 729, "WlanIoctlErrno", ERROR_INFO, I32;
    FS_SAVE_DATA_CERTIFICATE_VERIFICATION_FAILURE_COUNT = 730,
        "FsSaveDataCertificateVerificationFailureCount", FS_PROXY_ERROR_INFO2, U8;
    SD_CARD_ACTIVATION_MILLI_SECONDS = 731, "SdCardActivationMilliSeconds",
        SD_CARD_ACTIVATION_INFO, U32;
    GAME_CARD_LAST_AWAKEN_FAILURE_RESULT = 732, "GameCardLastAwakenFailureResult",
        GAME_CARD_DETAILED_ERROR_INFO, U32;
    GAME_CARD_INSERTED_TIMESTAMP = 733, "GameCardInsertedTimestamp",
        GAME_CARD_DETAILED_ERROR_INFO, I64;
    GAME_CARD_PREVIOUS_INSERTED_TIMESTAMP = 734, "GameCardPreviousInsertedTimestamp",
        GAME_CARD_DETAILED_ERROR_INFO, I64;
    WLAN_CHIP_RESET_TRIGGERED = 735, "WlanChipResetTriggered", WLAN_INFO, BOOL;
    NAND_NUM_READ_FAILURES = 736, "NANDNumReadFailures", NAND_ERROR_INFO, U32;
    NAND_NUM_READ_RECOVERIES = 737, "NANDNumReadRecoveries", NAND_ERROR_INFO, U32;
    NAND_NUM_WRITE_FAILURES = 738, "NANDNumWriteFailures", NAND_ERROR_INFO, U32;
    NAND_NUM_WRITE_RECOVERIES = 739, "NANDNumWriteRecoveries", NAND_ERROR_INFO, U32;
    WLAN_COMMAND_EVENT_HISTORY_V2 = 740, "WlanCommandEventHistoryV2", WLAN_INFO, U8_ARRAY;
    WLAN_CHIP_RESET_REASON = 741, "WlanChipResetReason", ERROR_INFO, I32;
    WLAN_ASSERT_DUMP_DATA = 742, "WlanAssertDumpData", ERROR_INFO, U8_ARRAY;
    APPLICATION_ERROR_FLAG = 743, "ApplicationErrorFlag", APPLICATION_INFO, BOOL;
    FS_ORPHANED_SAVE_DATA_TOTAL_SIZE = 744, "FsOrphanedSaveDataTotalSize",
        FS_PROXY_ERROR_INFO2, U32;
    FS_ORPHANED_SAVE_DATA_COUNT = 745, "FsOrphanedSaveDataCount", FS_PROXY_ERROR_INFO2, U16;
    MIGRATION_TYPE = 746, "MigrationType", MIGRATION_STATE_INFO, U8;
    MIGRATION_RESUME_COUNT = 747, "MigrationResumeCount", MIGRATION_STATE_INFO, U8;
    MIGRATION_STATE_DATA = 748, "MigrationStateData", MIGRATION_STATE_INFO, U8_ARRAY;
    WIN_VD_PC_ENVIRONMENT = 749, "WinVdPcEnvironment", WIN_VD_INFO, STRING;
    PSC_BLOCKING_PM_MODULE_LIST = 750, "PscBlockingPmModuleList",
        PSC_TRANSITION_STATE_INFO, U32_ARRAY;
    CRASH_REPORT_FLAG = 751, "CrashReportFlag", ERROR_INFO, BOOL;
    TOUCH_SCREEN_PANEL_VENDOR = 752, "TouchScreenPanelVendor", TOUCH_SCREEN_INFO, U8;
    GAME_CARD_REPORT_MISC_FLAGS = 753, "GameCardReportMiscFlags",
        GAME_CARD_DETAILED_ERROR_INFO, U32;
    GAME_CARD_REMOVED_TIMESTAMP = 754, "GameCardRemovedTimestamp",
        GAME_CARD_DETAILED_ERROR_INFO, I64;
    GAME_CARD_PACKAGE_ID = 755, "GameCardPackageId", GAME_CARD_DETAILED_ERROR_INFO, U8_ARRAY;
    GAME_CARD_INSERTED = 756, "GameCardInserted", GAME_CARD_DETAILED_ERROR_INFO, BOOL;
    ERPT_STARTUP_COUNT = 757, "ErptStartupCount", ERROR_INFO_AUTO, U32;
    FAT_SD_CARD_TOTAL_NUMBER_OF_LOGICAL_CLUSTERS = 758, "FatSdCardTotalNumberOfLogicalClusters",
        FS_PROXY_ERROR_INFO2, U32;
    FAT_SD_CARD_BYTE_PER_LOGICAL_SECTOR = 759, "FatSdCardBytePerLogicalSector",
        FS_PROXY_ERROR_INFO2, U32;
    FAT_SD_CARD_LOGICAL_SECTOR_PER_CLUSTER = 760, "FatSdCardLogicalSectorPerCluster",
        FS_PROXY_ERROR_INFO2, U32;
    FAT_SD_CARD_FORMAT_TYPE = 761, "FatSdCardFormatType", FS_PROXY_ERROR_INFO2, U8;
    FAT_SD_CARD_NUMBER_OF_FAT = 762, "FatSdCardNumberOfFat", FS_PROXY_ERROR_INFO2, U8;
    FAT_SD_CARD_SECTOR_PER_FAT = 763, "FatSdCardSectorPerFat", FS_PROXY_ERROR_INFO2, U32;
    FAT_SD_CARD_NUMBER_OF_RESERVED_SECTORS = 764, "FatSdCardNumberOfReservedSectors",
        FS_PROXY_ERROR_INFO2, U32;
    FAT_SD_CARD_FIRST_DATA_SECTOR = 765, "FatSdCardFirstDataSector", FS_PROXY_ERROR_INFO2, U32;
    FAT_SD_CARD_TOTAL_NUMBER_OF_SECTORS = 766, "FatSdCardTotalNumberOfSectors",
        FS_PROXY_ERROR_INFO3, U64;
    FAT_SD_CARD_CHECK_FLAGS = 767, "FatSdCardCheckFlags", FS_PROXY_ERROR_INFO3, U32;
    BLUETOOTH_HALTED_REASON = 768, "BluetoothHaltedReason", ERROR_INFO, U8;
    BLUETOOTH_HALTED_CURRENT_PM_STATE = 769, "BluetoothHaltedCurrentPmState", ERROR_INFO, U8;
    BLUETOOTH_HALTED_REQUESTED_PM_STATE = 770, "BluetoothHaltedRequestedPmState", ERROR_INFO, U8;
    BLUETOOTH_HALTED_BTP_API_FAILED_ID = 771, "BluetoothHaltedBtpApiFailedId", ERROR_INFO, U16;
    ROM_FS_RECOVERED_AES_FAILED_COUNT = 772, "RomFsRecoveredAesFailedCount",
        FS_PROXY_ERROR_INFO3, U32;
    DRIVER_RECOVERED_AES_FAILED_COUNT = 773, "DriverRecoveredAesFailedCount",
        FS_PROXY_ERROR_INFO3, U32;
    BLUETOOTH_IS_HALTED = 774, "BluetoothIsHalted", BLUETOOTH_ERROR_INFO, BOOL;
    BLUETOOTH_HALTED_HCI_COMMAND_OPCODE = 775, "BluetoothHaltedHciCommandOpcode", ERROR_INFO, U16;
    ACP_SUPPORTED_LANGUAGE_FLAG_FOR_NX_ADDON = 776, "AcpSupportedLanguageFlagForNxAddon",
        ACP_GENERAL_SETTINGS_INFO, U32;
    FS_SAVE_DATA_FILE_SYSTEM_PEAK_MOUNT_COUNT = 777, "FsSaveDataFileSystemPeakMountCount",
        FS_PROXY_ERROR_INFO3, I32;
    TEST_BOOL = 778, "TestBool", TEST, BOOL;
    TEST_I8_ARRAY = 779, "TestI8Array", TEST, I8_ARRAY;
    CLOUD_FRONT_AMZ_CF_ID = 780, "CloudFrontAmzCfId", ERROR_INFO, STRING;
    SSL_PROCESS_HEAP_ALLOCATABLE = 781, "SslProcessHeapAllocatable",
        NETWORK_SECURITY_CERTIFICATE_INFO, U32;
    APPLET_SYSLOG_IS_ATTACHED = 782, "AppletSyslogIsAttached", ERROR_INFO_AUTO, BOOL;
    FS_BIS_SAVE_DATA_FAILED_RETRY_MOUNT_COUNT = 783, "FsBisSaveDataFailedRetryMountCount",
        FS_PROXY_ERROR_INFO3, U32;
    FS_SD_SAVE_DATA_FAILED_RETRY_MOUNT_COUNT = 784, "FsSdSaveDataFailedRetryMountCount",
        FS_PROXY_ERROR_INFO3, U32;
    FS_BIS_SAVE_DATA_RECOVERED_RETRY_MOUNT_COUNT = 785, "FsBisSaveDataRecoveredRetryMountCount",
        FS_PROXY_ERROR_INFO3, U32;
    FS_SD_SAVE_DATA_RECOVERED_RETRY_MOUNT_COUNT = 786, "FsSdSaveDataRecoveredRetryMountCount",
        FS_PROXY_ERROR_INFO3, U32;
    BROWSER_ENGINE_OPEN_URL = 787, "BrowserEngineOpenUrl", ERROR_INFO, STRING;
    FS_VARIANT = 788, "FsVariant", SYSTEM_SETTING_INFO, U8;
    KNOWN_SERVER_FQDN_ID = 789, "KnownServerFqdnId", ERROR_INFO_AUTO, U32;
    ACP_STREAM_PLAY_SAVE_DATA_KEY_TYPE = 790, "AcpStreamPlaySaveDataKeyType",
        ACP_GENERAL_SETTINGS_INFO, U8;
    MOMENTARY_RAIL_USB_DISCONNECTION_DEVICE_TYPE = 793, "MomentaryRailUsbDisconnectionDeviceType",
        ERROR_INFO, U8;
    MOMENTARY_RAIL_USB_DISCONNECTION_RAIL_TYPE = 794, "MomentaryRailUsbDisconnectionRailType",
        ERROR_INFO, U8;
    TEST_STRING_NX = 1000, "TestStringNx", TEST_NX, STRING;
    BOOST_MODE_CURRENT_LIMIT = 1001, "BoostModeCurrentLimit", BATTERY_CHARGE_INFO, I32;
    CHARGE_CONFIGURATION = 1002, "ChargeConfiguration", BATTERY_CHARGE_INFO, I32;
    HIZ_MODE = 1003, "HizMode", BATTERY_CHARGE_INFO, BOOL;
    POWER_SUPPLY_PATH = 1004, "PowerSupplyPath", BATTERY_CHARGE_INFO, I32;
    CONTROLLER_POWER_SUPPLY_ACQUIRED = 1005, "ControllerPowerSupplyAcquired",
        BATTERY_CHARGE_INFO, BOOL;
    OTG_REQUESTED = 1006, "OtgRequested", BATTERY_CHARGE_INFO, BOOL;
    ADSP_EXCEPTION_REGISTERS = 1007, "AdspExceptionRegisters", ADSP_ERROR_INFO, U32_ARRAY;
    ADSP_EXCEPTION_SPSR = 1008, "AdspExceptionSpsr", ADSP_ERROR_INFO, U32;
    ADSP_EXCEPTION_ARM_MODE_REGISTERS = 1009, "AdspExceptionArmModeRegisters",
        ADSP_ERROR_INFO, U32_ARRAY;
    ADSP_EXCEPTION_STACK_ADDRESS = 1010, "AdspExceptionStackAddress", ADSP_ERROR_INFO, U32;
    ADSP_EXCEPTION_STACK_DUMP = 1011, "AdspExceptionStackDump", ADSP_ERROR_INFO, U32_ARRAY;
    ADSP_EXCEPTION_REASON = 1012, "AdspExceptionReason", ADSP_ERROR_INFO, U32;
    CPU_DVFS_TABLE_CLOCKS = 1013, "CpuDvfsTableClocks", POWER_CLOCK_INFO, U32_ARRAY;
    CPU_DVFS_TABLE_VOLTAGES = 1014, "CpuDvfsTableVoltages", POWER_CLOCK_INFO, I32_ARRAY;
    GPU_DVFS_TABLE_CLOCKS = 1015, "GpuDvfsTableClocks", POWER_CLOCK_INFO, U32_ARRAY;
    GPU_DVFS_TABLE_VOLTAGES = 1016, "GpuDvfsTableVoltages", POWER_CLOCK_INFO, I32_ARRAY;
    EMC_DVFS_TABLE_CLOCKS = 1017, "EmcDvfsTableClocks", POWER_CLOCK_INFO, U32_ARRAY;
    EMC_DVFS_TABLE_VOLTAGES = 1018, "EmcDvfsTableVoltages", POWER_CLOCK_INFO, I32_ARRAY;
    POWER_DOMAIN_ENABLE_FLAGS = 1019, "PowerDomainEnableFlags", POWER_CLOCK_INFO, U8_ARRAY;
    POWER_DOMAIN_VOLTAGES = 1020, "PowerDomainVoltages", POWER_CLOCK_INFO, I32_ARRAY;
    FUSE_INFO = 1021, "FuseInfo", POWER_CLOCK_INFO, U32_ARRAY;
    NAND_TYPE = 1022, "NANDType", NAND_TYPE_INFO, U8_ARRAY;
    BLUETOOTH_HID_PAIRING_INFO_COUNT = 1023, "BluetoothHidPairingInfoCount",
        BLUETOOTH_PAIRING_COUNT_INFO, U8;
    BLUETOOTH_AUDIO_PAIRING_INFO_COUNT = 1024, "BluetoothAudioPairingInfoCount",
        BLUETOOTH_PAIRING_COUNT_INFO, U8;
    BLUETOOTH_LE_PAIRING_INFO_COUNT = 1025, "BluetoothLePairingInfoCount",
        BLUETOOTH_PAIRING_COUNT_INFO, U8;
    NAND_PRE_EOL_INFO = 1026, "NANDPreEolInfo", NAND_EXTENDED_CSD, U32;
    NAND_DEVICE_LIFE_TIME_EST_TYP_A = 1027, "NANDDeviceLifeTimeEstTypA", NAND_EXTENDED_CSD, U32;
    NAND_DEVICE_LIFE_TIME_EST_TYP_B = 1028, "NANDDeviceLifeTimeEstTypB", NAND_EXTENDED_CSD, U32;
    OSCILLATOR_CLOCK = 1029, "OscillatorClock", POWER_CLOCK_INFO, U32;
    DRAM_ID = 1030, "DramId", POWER_CLOCK_INFO, U32;
    LAST_DVFS_THRESHOLD_TRIPPED = 1031, "LastDvfsThresholdTripped", THERMAL_INFO, I32;
    MODULE_CLOCK_ENABLE_FLAGS = 1032, "ModuleClockEnableFlags", POWER_CLOCK_INFO, U8_ARRAY;
    MODULE_POWER_ENABLE_FLAGS = 1033, "ModulePowerEnableFlags", POWER_CLOCK_INFO, U8_ARRAY;
    BLUETOOTH_AUDIO_CONNECTION_COUNT = 1034, "BluetoothAudioConnectionCount",
        BLUETOOTH_AUDIO_INFO, U8;
    CONTROLLER_STYLE_LIST = 1035, "ControllerStyleList", CONNECTED_CONTROLLER_INFO, U8_ARRAY;
}

#[cfg(test)]
mod tests {
    use std::format;

    use super::*;

    #[test]
    fn tables_are_sorted() {
        assert!(CATEGORIES.is_sorted_by(|a, b| a < b));
        assert!(FIELDS.is_sorted_by(|a, b| a.id < b.id));
    }

    #[test]
    fn finds_by_id() {
        assert_eq!(CategoryId::TEST.index(), Some(0));
        assert_eq!(
            CategoryId::BLUETOOTH_AUDIO_INFO.index(),
            Some(CategoryId::COUNT - 1)
        );
        assert_eq!(CategoryId(999).index(), None);

        let info = FieldId::FILE_SYSTEM_PATH.info().unwrap();
        assert_eq!(info.name, "FileSystemPath");
        assert_eq!(info.category, CategoryId::ERROR_INFO);
        assert_eq!(info.field_type, FieldType::STRING);
        assert!(info.is_encrypted);
        assert_eq!(FieldId(u32::MAX).info(), None);
        assert_eq!(FieldId(0x1_0000).info(), None);
        assert_eq!(
            format!("{:?}", FieldId::CONTROLLER_STYLE_LIST),
            "ControllerStyleList"
        );
        assert_eq!(FIELDS[0].name_start, 0);
        let last = FIELDS.last().unwrap();
        assert_eq!(
            usize::from(last.name_start) + usize::from(last.name_size),
            FIELD_NAMES.len()
        );
    }
}
