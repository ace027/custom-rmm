//! Security settings from the registry, WMI, the firewall API, Windows
//! Security Center, TPM Base Services and the local account database.
//!
//! Every reader returns the setting or the reason it could not be read, and
//! none falls back to "off". Nothing here writes.

use std::ffi::c_void;
use std::marker::PhantomData;

use rmm_proto::security::{
    Administrators, Antivirus, AntivirusSource, Encryption, EncryptionState, Firewall, MAX_MEMBERS,
    MAX_NAME, MAX_PRODUCTS, Member, MemberKind, Product, RemoteDesktop, SecurityChecks, Tpm, tidy,
};

use ::windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, RPC_E_CHANGED_MODE,
    TBS_E_TPM_NOT_FOUND,
};
use ::windows::Win32::NetworkManagement::NetManagement::{
    LOCALGROUP_MEMBERS_INFO_2, NetApiBufferFree, NetLocalGroupGetMembers, NetUserGetInfo,
    UF_ACCOUNTDISABLE, USER_INFO_1,
};
use ::windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, NET_FW_PROFILE_TYPE2, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE,
    NET_FW_PROFILE2_PUBLIC, NetFwPolicy2,
};
use ::windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use ::windows::Win32::Security::{
    CreateWellKnownSid, LookupAccountSidW, PSID, SID_NAME_USE, SidTypeAlias, SidTypeGroup,
    SidTypeUser, SidTypeWellKnownGroup, WinBuiltinAdministratorsSid,
};
use ::windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use ::windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use ::windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use ::windows::Win32::System::SecurityCenter::{
    IWSCProductList, WSC_SECURITY_PRODUCT_STATE_ON, WSC_SECURITY_PRODUCT_UP_TO_DATE,
    WSC_SECURITY_PROVIDER, WSC_SECURITY_PROVIDER_ANTIVIRUS, WSC_SECURITY_PROVIDER_FIREWALL,
    WSCProductList,
};
use ::windows::Win32::System::SystemInformation::{
    FIRMWARE_TYPE, FirmwareTypeBios, FirmwareTypeUefi, GetFirmwareType,
};
use ::windows::Win32::System::TpmBaseServices::{
    TBS_SUCCESS, TPM_DEVICE_INFO, TPM_VERSION_12, TPM_VERSION_20, Tbsi_GetDeviceInfo,
};
use ::windows::Win32::System::Variant::{VARIANT, VT_EMPTY, VT_NULL};
use ::windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_E_INVALID_NAMESPACE,
    WBEM_E_PROVIDER_LOAD_FAILURE, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WbemLocator,
};
use ::windows::core::{BSTR, IUnknown, Interface, PCWSTR, PWSTR, w};

use crate::Platform;
use crate::services::{ServiceState, Services};
use crate::windows::{Current, LocalBuf, ScmServices, registry_string};

/// Longest wait for the answer to a WMI query.
const WMI_WAIT_MS: i32 = 30_000;

type Read<T> = Result<T, String>;

fn failed(what: &str, e: &::windows::core::Error) -> String {
    format!("{what}: {} ({:#010x})", e.message(), e.code().0)
}

/// Read every setting. One that fails does not stop the others.
pub(crate) fn collect() -> SecurityChecks {
    let server = is_server();
    // Dropped last, after every COM object below.
    let com = Com::init();
    let com = com.as_ref().map_err(Clone::clone);
    SecurityChecks {
        encryption: com.clone().and_then(|c| encryption(c, server)).into(),
        tpm: tpm().into(),
        secure_boot: secure_boot().into(),
        antivirus: com.clone().and_then(|c| antivirus(c, server)).into(),
        firewall: com.clone().and_then(|c| firewall(c, server)).into(),
        administrators: administrators().into(),
        remote_desktop: remote_desktop().into(),
        smb1: smb1(com).into(),
        uac: uac().into(),
    }
}

/// Whether this is Windows Server.
fn is_server() -> bool {
    registry_string(w!("InstallationType")).is_some_and(|t| t.starts_with("Server"))
}

// ---------------------------------------------------------------- registry

/// A DWORD of the 64-bit view of `HKLM`; `None` when it is not set.
fn dword(key: PCWSTR, name: PCWSTR) -> Read<Option<u32>> {
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: `key` and `name` are NUL-terminated and `value` provides the
    // four bytes passed as its size.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
            None,
            Some((&raw mut value).cast::<c_void>()),
            Some(&mut size),
        )
    };
    match r {
        ERROR_SUCCESS => Ok(Some(value)),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        e => Err(failed("read registry", &e.to_hresult().into())),
    }
}

/// The first of `places` that is set: policies come before local settings.
fn first_dword(places: &[(PCWSTR, PCWSTR)]) -> Read<Option<u32>> {
    for (key, name) in places {
        if let Some(v) = dword(*key, *name)? {
            return Ok(Some(v));
        }
    }
    Ok(None)
}

fn uac() -> Read<bool> {
    let key = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System");
    dword(key, w!("EnableLUA"))?
        .map(|v| v != 0)
        .ok_or_else(|| "EnableLUA is not set".into())
}

fn remote_desktop() -> Read<RemoteDesktop> {
    let policy = w!("SOFTWARE\\Policies\\Microsoft\\Windows NT\\Terminal Services");
    let deny = first_dword(&[
        (policy, w!("fDenyTSConnections")),
        (
            w!("SYSTEM\\CurrentControlSet\\Control\\Terminal Server"),
            w!("fDenyTSConnections"),
        ),
    ])?;
    let nla = first_dword(&[
        (policy, w!("UserAuthentication")),
        (
            w!("SYSTEM\\CurrentControlSet\\Control\\Terminal Server\\WinStations\\RDP-Tcp"),
            w!("UserAuthentication"),
        ),
    ])?;
    Ok(RemoteDesktop {
        // Windows refuses connections unless the value says otherwise.
        enabled: deny == Some(0),
        nla_required: nla.map(|v| v != 0),
    })
}

// ---------------------------------------------------------------- firmware

fn secure_boot() -> Read<bool> {
    let mut kind = FIRMWARE_TYPE::default();
    // SAFETY: `kind` is a valid out pointer.
    unsafe { GetFirmwareType(&mut kind) }.map_err(|e| failed("read firmware type", &e))?;
    #[allow(non_upper_case_globals)]
    match kind {
        // Only UEFI has Secure Boot.
        FirmwareTypeBios => Ok(false),
        FirmwareTypeUefi => dword(
            w!("SYSTEM\\CurrentControlSet\\Control\\SecureBoot\\State"),
            w!("UEFISecureBootEnabled"),
        )?
        .map(|v| v != 0)
        .ok_or_else(|| "Windows does not report Secure Boot".into()),
        _ => Err("unknown firmware type".into()),
    }
}

fn tpm() -> Read<Tpm> {
    let mut info = TPM_DEVICE_INFO {
        structVersion: TPM_VERSION_20,
        ..Default::default()
    };
    // SAFETY: `info` provides the bytes passed as its size.
    let r = unsafe {
        Tbsi_GetDeviceInfo(
            size_of::<TPM_DEVICE_INFO>() as u32,
            (&raw mut info).cast::<c_void>(),
        )
    };
    if r == TBS_SUCCESS {
        return Ok(Tpm {
            present: true,
            version: match info.tpmVersion {
                TPM_VERSION_12 => Some("1.2".into()),
                TPM_VERSION_20 => Some("2.0".into()),
                _ => None,
            },
        });
    }
    if r == TBS_E_TPM_NOT_FOUND.0 as u32 {
        return Ok(Tpm {
            present: false,
            version: None,
        });
    }
    Err(format!("TPM Base Services answered {r:#010x}"))
}

// --------------------------------------------------------------------- COM

/// COM on this thread, released on drop. Not `Send`, so it cannot be released
/// on another thread.
struct Com {
    release: bool,
    _thread: PhantomData<*const ()>,
}

impl Com {
    fn init() -> Read<Self> {
        // SAFETY: balanced by CoUninitialize in `drop` on this same thread.
        let r = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // Already initialized in another mode: usable, but not ours to release.
        let release = r != RPC_E_CHANGED_MODE;
        if release {
            r.ok().map_err(|e| failed("start COM", &e))?;
        }
        Ok(Self {
            release,
            _thread: PhantomData,
        })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.release {
            // SAFETY: pairs with the successful CoInitializeEx in `init`.
            unsafe { CoUninitialize() };
        }
    }
}

/// Talk to a WMI proxy encrypted and as this account; the BitLocker provider
/// refuses anything less. COM keeps these settings per interface, so pass the
/// interface that is called itself, never the result of a `cast`.
fn secure_proxy(proxy: &IUnknown) -> ::windows::core::Result<()> {
    // SAFETY: `proxy` is a live COM proxy; no authentication data is passed.
    unsafe {
        CoSetProxyBlanket(
            proxy,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
}

/// A connection to one WMI namespace.
struct Wmi<'a> {
    services: IWbemServices,
    _com: &'a Com,
}

impl<'a> Wmi<'a> {
    fn connect(com: &'a Com, namespace: &str) -> ::windows::core::Result<Self> {
        let empty = BSTR::new();
        // SAFETY: COM is initialized on this thread for as long as `com` lives.
        let locator: IWbemLocator =
            unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }?;
        // SAFETY: every string outlives the call; empty ones mean "this
        // account" and "default".
        let services = unsafe {
            locator.ConnectServer(
                &BSTR::from(namespace),
                &empty,
                &empty,
                &empty,
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &empty,
                None,
            )
        }?;
        secure_proxy((&services).into())?;
        Ok(Self {
            services,
            _com: com,
        })
    }

    /// The first object `query` finds.
    fn first(&self, query: &str) -> Read<Option<IWbemClassObject>> {
        let what = "ask WMI";
        // SAFETY: both strings outlive the call.
        let found = unsafe {
            self.services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(query),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }
        .map_err(|e| failed(what, &e))?;
        secure_proxy((&found).into()).map_err(|e| failed(what, &e))?;
        let mut row = [None];
        let mut count = 0u32;
        // SAFETY: `row` and `count` are valid for writes during the call.
        let r = unsafe { found.Next(WMI_WAIT_MS, &mut row, &mut count) };
        r.ok().map_err(|e| failed(what, &e))?;
        let [row] = row;
        // 0 is one object, 1 is the end; anything else is a timeout.
        match r.0 {
            0 | 1 => Ok(row),
            _ => Err("WMI did not answer in time".into()),
        }
    }

    /// The `Output` object of a static method without parameters.
    fn output_of(&self, class: &str, method: &str) -> Read<IWbemClassObject> {
        let what = "call WMI";
        let mut out = None;
        // SAFETY: the strings outlive the call and `out` is a valid out pointer.
        unsafe {
            self.services.ExecMethod(
                &BSTR::from(class),
                &BSTR::from(method),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                None,
                Some(&mut out),
                None,
            )
        }
        .map_err(|e| failed(what, &e))?;
        let out: IWbemClassObject = out.ok_or("WMI returned nothing")?;
        property(&out, w!("Output"))
            .and_then(|v| IUnknown::try_from(&v).ok())
            .and_then(|u| u.cast().ok())
            .ok_or_else(|| "WMI returned no output".into())
    }
}

/// A property that exists and is not null.
fn property(object: &IWbemClassObject, name: PCWSTR) -> Option<VARIANT> {
    let mut v = VARIANT::default();
    // SAFETY: `name` is NUL-terminated and `v` is a valid out pointer, which
    // the variant's own drop releases.
    unsafe { object.Get(name, 0, &mut v, None, None) }.ok()?;
    // SAFETY: every variant has a type tag.
    let kind = unsafe { v.Anonymous.Anonymous.vt };
    (kind != VT_NULL && kind != VT_EMPTY).then_some(v)
}

fn number(object: &IWbemClassObject, name: PCWSTR) -> Option<u32> {
    let v = property(object, name)?;
    // WMI hands unsigned 32-bit numbers over as signed ones.
    i32::try_from(&v)
        .map(|n| n as u32)
        .or_else(|_| u32::try_from(&v))
        .ok()
}

fn flag(object: &IWbemClassObject, name: PCWSTR) -> Option<bool> {
    bool::try_from(&property(object, name)?).ok()
}

// -------------------------------------------------------------- encryption

fn encryption(com: &Com, server: bool) -> Read<Encryption> {
    bitlocker(com).map_err(|e| {
        // BitLocker is an optional feature of Windows Server. This is not
        // "not encrypted": removing the feature does not decrypt a drive.
        let absent = [WBEM_E_INVALID_NAMESPACE, WBEM_E_PROVIDER_LOAD_FAILURE]
            .iter()
            .any(|c| e.ends_with(&format!("({:#010x})", c.0)));
        if server && absent {
            format!("BitLocker is probably not installed on this server; {e}")
        } else {
            e
        }
    })
}

fn bitlocker(com: &Com) -> Read<Encryption> {
    let wmi = Wmi::connect(com, "ROOT\\CIMV2\\Security\\MicrosoftVolumeEncryption")
        .map_err(|e| failed("open BitLocker", &e))?;
    let drive = std::env::var("SystemDrive")
        .ok()
        .filter(|d| matches!(d.as_bytes(), [l, b':'] if l.is_ascii_alphabetic()))
        .unwrap_or_else(|| "C:".into());
    let volume = wmi
        .first(&format!(
            "SELECT * FROM Win32_EncryptableVolume WHERE DriveLetter = '{drive}'"
        ))?
        .ok_or("BitLocker does not know the Windows drive")?;
    let protected = match number(&volume, w!("ProtectionStatus")) {
        Some(0) => false,
        Some(1) => true,
        _ => return Err("BitLocker cannot tell whether the drive is protected".into()),
    };
    Ok(Encryption {
        protected,
        state: number(&volume, w!("ConversionStatus")).and_then(encryption_state),
    })
}

fn encryption_state(code: u32) -> Option<EncryptionState> {
    Some(match code {
        0 => EncryptionState::Decrypted,
        1 => EncryptionState::Encrypted,
        2 | 4 => EncryptionState::Encrypting,
        3 | 5 => EncryptionState::Decrypting,
        _ => return None,
    })
}

// --------------------------------------------------------------- antivirus

fn antivirus(com: &Com, server: bool) -> Read<Antivirus> {
    if server {
        return Ok(Antivirus {
            source: AntivirusSource::Defender,
            products: vec![defender(com)?],
        });
    }
    Ok(Antivirus {
        source: AntivirusSource::SecurityCenter,
        products: security_center(com, WSC_SECURITY_PROVIDER_ANTIVIRUS)?,
    })
}

/// The products registered with Windows Security Center, which only exists on
/// client editions.
fn security_center(_com: &Com, provider: WSC_SECURITY_PROVIDER) -> Read<Vec<Product>> {
    let what = "ask Windows Security Center";
    let ask = || -> ::windows::core::Result<Vec<Product>> {
        // SAFETY: COM is initialized on this thread for as long as `_com` lives.
        let list: IWSCProductList =
            unsafe { CoCreateInstance(&WSCProductList, None, CLSCTX_INPROC_SERVER) }?;
        // SAFETY: called once per list, before anything is read from it.
        unsafe { list.Initialize(provider) }?;
        // SAFETY: the list is initialized.
        let count = u32::try_from(unsafe { list.Count() }?).unwrap_or(0);
        (0..count.min(MAX_PRODUCTS as u32))
            .map(|i| {
                // SAFETY: `i` is below the count; the product stays alive
                // while it is read.
                unsafe {
                    let p = list.get_Item(i)?;
                    Ok(Product {
                        name: tidy(&p.ProductName()?.to_string(), MAX_NAME),
                        enabled: p.ProductState()? == WSC_SECURITY_PRODUCT_STATE_ON,
                        // Only antivirus has definitions.
                        up_to_date: (provider == WSC_SECURITY_PROVIDER_ANTIVIRUS)
                            .then(|| p.SignatureStatus().ok())
                            .flatten()
                            .map(|s| s == WSC_SECURITY_PRODUCT_UP_TO_DATE),
                        definitions_age_days: None,
                    })
                }
            })
            .collect()
    };
    ask().map_err(|e| failed(what, &e))
}

/// Microsoft Defender's own state.
fn defender(com: &Com) -> Read<Product> {
    let status = Wmi::connect(com, "ROOT\\Microsoft\\Windows\\Defender")
        .map_err(|e| failed("open Microsoft Defender", &e))?
        .first("SELECT * FROM MSFT_MpComputerStatus")?
        .ok_or("Microsoft Defender reports nothing")?;
    let on = flag(&status, w!("AntivirusEnabled")).ok_or("Microsoft Defender reports no state")?;
    let live = flag(&status, w!("RealTimeProtectionEnabled")).unwrap_or(false);
    Ok(Product {
        name: "Microsoft Defender Antivirus".into(),
        enabled: on && live,
        up_to_date: None,
        // The largest values mean "never".
        definitions_age_days: number(&status, w!("AntivirusSignatureAge"))
            .filter(|days| *days < u32::from(u16::MAX)),
    })
}

// ---------------------------------------------------------------- firewall

fn firewall(com: &Com, server: bool) -> Read<Firewall> {
    // The API needs the service; without it no profile filters anything.
    let service = ScmServices
        .query("MpsSvc")
        .map_err(|e| format!("read the firewall service: {e}"))?;
    let (domain, private, public) = match service {
        ServiceState::Stopped | ServiceState::Missing => (false, false, false),
        ServiceState::Running => {
            // SAFETY: COM is initialized on this thread for as long as `com` lives.
            let policy: INetFwPolicy2 =
                unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_ALL) }
                    .map_err(|e| failed("open the firewall", &e))?;
            let standard = w!("SOFTWARE\\Policies\\Microsoft\\WindowsFirewall\\StandardProfile");
            (
                profile(
                    &policy,
                    NET_FW_PROFILE2_DOMAIN,
                    &[w!(
                        "SOFTWARE\\Policies\\Microsoft\\WindowsFirewall\\DomainProfile"
                    )],
                )?,
                profile(
                    &policy,
                    NET_FW_PROFILE2_PRIVATE,
                    &[
                        w!("SOFTWARE\\Policies\\Microsoft\\WindowsFirewall\\PrivateProfile"),
                        standard,
                    ],
                )?,
                profile(
                    &policy,
                    NET_FW_PROFILE2_PUBLIC,
                    &[
                        w!("SOFTWARE\\Policies\\Microsoft\\WindowsFirewall\\PublicProfile"),
                        standard,
                    ],
                )?,
            )
        }
        ServiceState::StartPending | ServiceState::StopPending => {
            return Err("the firewall service is starting or stopping".into());
        }
    };
    Ok(Firewall {
        domain,
        private,
        public,
        other_products: if server {
            None
        } else {
            security_center(com, WSC_SECURITY_PROVIDER_FIREWALL).ok()
        },
    })
}

/// Whether a firewall profile is on: group policy wins over the local setting,
/// which is all the API reports.
fn profile(
    policy: &INetFwPolicy2,
    kind: NET_FW_PROFILE_TYPE2,
    policy_keys: &[PCWSTR],
) -> Read<bool> {
    for key in policy_keys {
        if let Some(v) = dword(*key, w!("EnableFirewall"))? {
            return Ok(v != 0);
        }
    }
    // SAFETY: `policy` is a live COM object and `kind` names one profile.
    unsafe { policy.get_FirewallEnabled(kind) }
        .map(|on| on.as_bool())
        .map_err(|e| failed("read a firewall profile", &e))
}

// -------------------------------------------------------------------- SMB 1

fn smb1(com: Read<&Com>) -> Read<bool> {
    let key = w!("SYSTEM\\CurrentControlSet\\Services\\LanmanServer\\Parameters");
    if dword(key, w!("SMB1"))? == Some(0) {
        return Ok(false);
    }
    // Unset means "on" to old versions and "not installed" to new ones, so the
    // file server has to say.
    let config = Wmi::connect(com?, "ROOT\\Microsoft\\Windows\\SMB")
        .map_err(|e| failed("open the file server", &e))?
        .output_of("MSFT_SmbServerConfiguration", "GetConfiguration")?;
    flag(&config, w!("EnableSMB1Protocol")).ok_or_else(|| "the file server does not say".into())
}

// ----------------------------------------------------------- administrators

/// Frees a buffer of the network management API on drop.
struct NetBuf(*mut u8);

impl Drop for NetBuf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated by a Net* call and freed once, here.
            unsafe { NetApiBufferFree(Some(self.0.cast::<c_void>())) };
        }
    }
}

/// The Administrators group's name, which differs by language.
fn administrators_group() -> Read<Vec<u16>> {
    // u64 elements align the buffer; 72 bytes hold the largest SID (68).
    let mut sid = [0u64; 9];
    let mut size = 72u32;
    let psid = PSID(sid.as_mut_ptr().cast::<c_void>());
    // SAFETY: `sid` provides `size` writable bytes.
    unsafe { CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(psid), &mut size) }
        .map_err(|e| failed("build the administrators SID", &e))?;
    let (mut name, mut domain) = ([0u16; 257], [0u16; 257]);
    let (mut nlen, mut dlen) = (257u32, 257u32);
    let mut kind = SID_NAME_USE::default();
    // SAFETY: both buffers provide the lengths passed and `psid` is valid.
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            psid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut nlen,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut dlen,
            &mut kind,
        )
    }
    .map_err(|e| failed("look up the administrators group", &e))?;
    Ok(name[..nlen as usize]
        .iter()
        .copied()
        .chain(Some(0))
        .collect())
}

fn sid_string(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    // SAFETY: `sid` is valid and `text` a valid out pointer; the string is
    // freed by `LocalBuf`.
    unsafe { ConvertSidToStringSidW(sid, &mut text) }.ok()?;
    let _free = LocalBuf(text.0.cast::<c_void>());
    // SAFETY: on success `text` is a NUL-terminated UTF-16 string.
    unsafe { text.to_string() }.ok()
}

/// Whether the local account `name` is disabled.
fn disabled(name: &str) -> Option<bool> {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut buf = NetBuf(std::ptr::null_mut());
    // SAFETY: `name` is NUL-terminated and `buf.0` a valid out pointer.
    let r = unsafe { NetUserGetInfo(PCWSTR::null(), PCWSTR(name.as_ptr()), 1, &mut buf.0) };
    if r != 0 || buf.0.is_null() {
        return None;
    }
    // SAFETY: level 1 succeeded, so the buffer holds an aligned USER_INFO_1.
    let flags = unsafe { (*buf.0.cast::<USER_INFO_1>()).usri1_flags };
    Some(flags.contains(UF_ACCOUNTDISABLE))
}

fn administrators() -> Read<Administrators> {
    let group = administrators_group()?;
    // The account database knows this device by its (at most 15 letter) name.
    let device: String = Current
        .hostname()
        .unwrap_or_default()
        .chars()
        .take(15)
        .collect();
    let mut buf = NetBuf(std::ptr::null_mut());
    let (mut read, mut total) = (0u32, 0u32);
    // SAFETY: `group` is NUL-terminated and the out pointers are valid; the
    // buffer is freed by `NetBuf`.
    let r = unsafe {
        NetLocalGroupGetMembers(
            PCWSTR::null(),
            PCWSTR(group.as_ptr()),
            2,
            &mut buf.0,
            64 * 1024,
            &mut read,
            &mut total,
            None,
        )
    };
    if r != 0 && r != ERROR_MORE_DATA.0 {
        return Err(format!("list administrators: error {r}"));
    }
    let entries = if buf.0.is_null() {
        &[]
    } else {
        // SAFETY: the call returned `read` entries of level 2 in the buffer,
        // which outlives this borrow.
        unsafe {
            std::slice::from_raw_parts(buf.0.cast::<LOCALGROUP_MEMBERS_INFO_2>(), read as usize)
        }
    };
    let mut members: Vec<Member> = Vec::with_capacity(entries.len().min(MAX_MEMBERS));
    for e in entries {
        let Some(sid) = sid_string(e.lgrmi2_sid) else {
            return Err("an administrator has an unreadable identifier".into());
        };
        let name = if e.lgrmi2_domainandname.is_null() {
            None
        } else {
            // SAFETY: not null, so a NUL-terminated string in the buffer.
            Some(String::from_utf16_lossy(unsafe {
                e.lgrmi2_domainandname.as_wide()
            }))
        }
        .filter(|n| !n.is_empty());
        #[allow(non_upper_case_globals)]
        let kind = match e.lgrmi2_sidusage {
            SidTypeUser => MemberKind::User,
            SidTypeGroup | SidTypeAlias | SidTypeWellKnownGroup => MemberKind::Group,
            _ => MemberKind::Other,
        };
        let local = name
            .as_deref()
            .and_then(|n| n.split_once('\\'))
            .filter(|(d, _)| kind == MemberKind::User && d.eq_ignore_ascii_case(&device))
            .map(|(_, n)| n);
        members.push(Member {
            disabled: local.and_then(disabled),
            name: name.map(|n| tidy(&n, MAX_NAME)),
            sid,
            kind,
        });
    }
    // A fixed order, so that only a real change looks like one.
    members.sort_by(|a, b| a.sid.cmp(&b.sid));
    let truncated = members.len() > MAX_MEMBERS || total > read;
    members.truncate(MAX_MEMBERS);
    Ok(Administrators { members, truncated })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows what this machine answered; run with `--nocapture`.
    #[test]
    fn settings_are_read_on_this_machine() {
        let c = collect();
        println!("{c:#?}");
        assert_eq!(c.check(), Ok(()));
        // An administrator may read everything here.
        assert!(!format!("{c:?}").contains("0x80041003"), "access denied");
        // Read, or missing for a reason that a person can act on.
        assert!(
            c.encryption.value.is_some()
                || c.encryption
                    .error
                    .as_deref()
                    .is_some_and(|e| e.starts_with("BitLocker is probably not installed")),
            "{:?}",
            c.encryption
        );
        // These need no optional feature and no special rights.
        assert!(c.uac.value.is_some(), "{:?}", c.uac);
        assert!(c.tpm.value.is_some(), "{:?}", c.tpm);
        assert!(c.secure_boot.value.is_some(), "{:?}", c.secure_boot);
        assert!(c.remote_desktop.value.is_some(), "{:?}", c.remote_desktop);
        assert!(c.firewall.value.is_some(), "{:?}", c.firewall);
        assert!(c.smb1.value.is_some(), "{:?}", c.smb1);
        let admins = c.administrators.value.expect("administrators");
        // The built-in Administrator cannot leave the group.
        let builtin = admins
            .members
            .iter()
            .find(|m| m.sid.ends_with("-500"))
            .expect("built-in administrator");
        assert_eq!(builtin.kind, MemberKind::User);
        assert!(builtin.disabled.is_some(), "{builtin:?}");
    }

    #[test]
    fn a_missing_value_is_not_zero() {
        let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
        assert_eq!(dword(key, w!("NoSuchValue")), Ok(None));
        assert_eq!(dword(w!("SOFTWARE\\NoSuchKeyHere"), w!("X")), Ok(None));
        // Present, but text.
        assert!(dword(key, w!("ProductName")).is_err());
    }

    #[test]
    fn conversion_codes() {
        assert_eq!(encryption_state(1), Some(EncryptionState::Encrypted));
        assert_eq!(encryption_state(4), Some(EncryptionState::Encrypting));
        assert_eq!(encryption_state(9), None);
    }
}
