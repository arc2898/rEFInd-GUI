use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CpuInfo {
    pub model: String,
    pub cores: u32,
    pub threads: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PartitionInfo {
    pub device: String,
    pub partition_number: u32,
    pub size_bytes: u64,
    pub free_bytes: u64,
    pub filesystem: String,
    pub label: Option<String>,
    pub uuid: String,
    pub part_uuid: String,
    pub is_esp: bool,
    pub mount_point: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DiskType {
    Disk,
    Partition,
    Removable,
    Unknown,
}

impl Default for DiskType {
    fn default() -> Self {
        Self::Unknown
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DiskInfo {
    pub device: String,
    pub model: String,
    pub size_bytes: u64,
    pub type_: DiskType,
    pub partitions: Vec<PartitionInfo>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BootEntry {
    pub boot_num: u16,
    pub label: String,
    pub path: String,
    pub is_active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BootMode {
    Bios,
    Uefi,
    Unknown,
}

impl Default for BootMode {
    fn default() -> Self {
        Self::Unknown
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Distro {
    Arch,
    Ubuntu,
    Fedora,
    Debian,
    NixOS,
    Windows,
    Other(String),
}

impl Default for Distro {
    fn default() -> Self {
        Self::Other("Unknown".to_owned())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SystemInfo {
    pub hostname: String,
    pub kernel_release: String,
    pub kernel_version: String,
    pub architecture: String,
    pub boot_mode: BootMode,
    /// None means firmware Secure Boot state could not be read.
    pub secure_boot: Option<bool>,
    pub distro: Option<String>,
    pub distro_version: Option<String>,
    pub distro_id: Option<String>,
    pub cpu: CpuInfo,
    pub memory: MemoryInfo,
    pub refind_installed: bool,
    pub refind_version: Option<String>,
    pub refind_path: Option<PathBuf>,
    pub disks: Vec<DiskInfo>,
}

impl SystemInfo {
    pub async fn collect() -> anyhow::Result<Self> {
        let os = std::env::consts::OS;
        let uname = if os == "linux" {
            std::process::Command::new("uname")
                .arg("-srm")
                .output()
                .ok()
        } else {
            None
        };

        let kernel_info = uname
            .as_ref()
            .and_then(|output| String::from_utf8(output.stdout.clone()).ok())
            .map(|v| v.trim().to_owned())
            .unwrap_or_else(|| match os {
                "windows" => format!("Windows {}", std::env::consts::ARCH),
                _ => format!("Linux {} 6.8.0", std::env::consts::ARCH),
            });

        let parts: Vec<&str> = kernel_info.split_whitespace().collect();
        let kernel_release = parts.get(1).copied().unwrap_or("6.8.0").to_owned();
        let architecture = parts.get(2).copied().unwrap_or(std::env::consts::ARCH).to_owned();
        let os_release = if os == "linux" { read_os_release() } else { None };
        let distro_name = os_release
            .as_ref()
            .and_then(|release| release.pretty_name.clone())
            .or_else(|| os_release.as_ref().map(|release| release.name.clone()))
            .unwrap_or_else(|| match os {
                "windows" => "Windows".to_owned(),
                _ => "Linux".to_owned(),
            });
        let distro_version = os_release.as_ref().and_then(|release| release.version.clone());
        let distro_id = os_release.as_ref().and_then(|release| release.id.clone());
        let cpu = read_cpu_info();
        let memory = read_memory_info();
        let disks = if os == "linux" { read_disk_info().unwrap_or_default() } else { Vec::new() };
        let secure_boot = if os == "linux" { read_secure_boot_enabled() } else { None };
        let refind_path = if os == "linux" { detect_refind_path() } else { None };

        Ok(Self {
            hostname: hostname::get()
                .ok()
                .and_then(|value| value.into_string().ok())
                .unwrap_or_else(|| "localhost".to_owned()),
            kernel_release: kernel_release.clone(),
            kernel_version: if os == "windows" {
                format!("Windows kernel {}", kernel_release)
            } else {
                format!("Linux kernel {}", kernel_release)
            },
            architecture,
            boot_mode: detect_efi_mode_for_platform(os),
            secure_boot,
            distro: Some(distro_name),
            distro_version: Some(distro_version.clone().unwrap_or_else(|| match os {
                "windows" => "Unknown".to_owned(),
                _ => "Unknown".to_owned(),
            })),
            distro_id: Some(distro_id.clone().unwrap_or_else(|| os.to_owned())),
            cpu,
            memory,
            refind_installed: refind_path.is_some(),
            refind_version: None,
            refind_path,
            disks,
        })
    }
}

fn scan_lsblk_esp(output: &str) -> anyhow::Result<Vec<EspInfo>> {
    let value: serde_json::Value = serde_json::from_str(output)?;
    let devices = value
        .get("blockdevices")
        .and_then(|d| d.as_array())
        .map(|items| items.as_slice())
        .unwrap_or_default();
    let mut esps = Vec::new();

    for device in devices {
        let name = device.get("name").and_then(|n| n.as_str()).unwrap_or_default();
        let kind = device.get("type").and_then(|t| t.as_str()).unwrap_or_default();
        let size = device.get("size").and_then(|s| s.as_str()).unwrap_or("0");
        let fstype = device.get("fstype").and_then(|f| f.as_str()).unwrap_or_default();
        let parttype = device.get("parttype").and_then(|v| v.as_str()).unwrap_or_default();
        let uuid = device.get("uuid").and_then(|u| u.as_str()).unwrap_or_default();
        let part_uuid = device.get("partuuid").and_then(|u| u.as_str()).unwrap_or_default();
        let label = device.get("label").and_then(|l| l.as_str()).unwrap_or_default();
        let mountpoints = device
            .get("mountpoints")
            .and_then(|m| m.as_array())
            .map(|mounts| {
                mounts
                    .iter()
                    .filter_map(|m| m.as_str())
                    .filter(|m| !m.trim().is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        const EFI_SYSTEM_PARTITION_GUID: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
        let is_efi_mount = mountpoints.iter().any(|mount| {
            let normalized = mount.trim_end_matches('/');
            matches!(normalized, "/boot/efi" | "/efi" | "/boot")
        });
        let is_fat = matches!(fstype.to_ascii_lowercase().as_str(), "vfat" | "fat" | "fat32" | "fat16");
        let is_esp = parttype.eq_ignore_ascii_case(EFI_SYSTEM_PARTITION_GUID)
            || (is_fat && is_efi_mount);

        // A normal data partition must never be presented as an EFI System Partition.
        if kind != "part" || !is_esp {
            continue;
        }

        let mount_point = mountpoints
            .iter()
            .filter(|m| !m.is_empty())
            .map(PathBuf::from)
            .next();

        esps.push(EspInfo {
            device: if name.starts_with("/dev/") { name.to_string() } else { format!("/dev/{}", name) },
            partition_number: trailing_partition_number(name),
            size_bytes: json_size_to_bytes(device.get("size")),
            free_bytes: 0,
            filesystem: fstype.to_string(),
            label: if label.is_empty() { None } else { Some(label.to_string()) },
            uuid: uuid.to_string(),
            part_uuid: if part_uuid.is_empty() { uuid.to_string() } else { part_uuid.to_string() },
            is_system_esp: mount_point.as_ref().is_some_and(|mp| mp.to_string_lossy().contains("/boot/efi")),
            has_refind: mount_point.as_ref().is_some_and(|mp| mp.join("EFI/refind").exists()),
            refind_path: mount_point.as_ref().map(|mp| mp.join("EFI/refind")),
            mount_point,
            boot_entries: Vec::new(),
        });
    }

    Ok(esps)
}

fn parse_size_to_bytes(value: &str) -> u64 {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let split_at = trimmed
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(trimmed.len());
    let (number, suffix) = trimmed.split_at(split_at);
    let Ok(amount) = number.parse::<f64>() else { return 0; };
    if !amount.is_finite() || amount < 0.0 {
        return 0;
    }
    let multiplier = match suffix.trim().to_ascii_uppercase().as_str() {
        "" | "B" => 1.0,
        "K" | "KB" | "KIB" => 1024.0,
        "M" | "MB" | "MIB" => 1024.0_f64.powi(2),
        "G" | "GB" | "GIB" => 1024.0_f64.powi(3),
        "T" | "TB" | "TIB" => 1024.0_f64.powi(4),
        _ => return 0,
    };
    let bytes = amount * multiplier;
    if bytes >= u64::MAX as f64 { u64::MAX } else { bytes.round() as u64 }
}

fn json_size_to_bytes(value: Option<&serde_json::Value>) -> u64 {
    let Some(value) = value else { return 0; };
    value.as_u64().or_else(|| value.as_str().map(parse_size_to_bytes)).unwrap_or(0)
}

fn trailing_partition_number(device_name: &str) -> u32 {
    let reversed: String = device_name.chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    reversed.chars().rev().collect::<String>().parse().unwrap_or(0)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EspInfo {
    pub device: String,
    pub partition_number: u32,
    pub size_bytes: u64,
    pub free_bytes: u64,
    pub filesystem: String,
    pub label: Option<String>,
    pub uuid: String,
    pub part_uuid: String,
    pub is_system_esp: bool,
    pub has_refind: bool,
    pub refind_path: Option<PathBuf>,
    pub mount_point: Option<PathBuf>,
    pub boot_entries: Vec<BootEntry>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct KernelInfo {
    pub distro: Option<String>,
    pub version: String,
    pub architecture: String,
    pub vmlinuz: PathBuf,
    pub initramfs: Vec<InitramfsEntry>,
    pub fallback_initramfs: Option<PathBuf>,
    pub is_signed: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct InitramfsEntry {
    pub path: PathBuf,
    pub size: u64,
    pub type_: InitramfsType,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum InitramfsType {
    Initramfs,
    Initrd,
    Unknown,
}

impl Default for InitramfsType {
    fn default() -> Self {
        Self::Unknown
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SecureBootStatus {
    pub state: SecureBootState,
    pub setup_mode: Option<bool>,
    pub secure_boot_enabled: Option<bool>,
    pub pk: Option<String>,
    pub kek: Vec<String>,
    pub db: Vec<String>,
    pub dbx: Vec<String>,
    pub mok_list: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SecureBootState {
    Enabled,
    Disabled,
    SetupMode,
    Unknown,
}

impl Default for SecureBootState {
    fn default() -> Self {
        Self::Unknown
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SbctlStatus {
    pub installed: bool,
    pub setup_mode: bool,
    pub secure_boot: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TransactionManager {
    pub operations: Vec<String>,
}

impl TransactionManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, operation: impl Into<String>) {
        self.operations.push(operation.into());
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DistroDetector;

impl DistroDetector {
    pub fn detect() -> Distro {
        let os = std::env::consts::OS;
        match os {
            "linux" => {
                if let Some(release) = read_os_release() {
                    let id = release.id.unwrap_or_default();
                    match id.to_ascii_lowercase().as_str() {
                        "arch" | "archlinux" => Distro::Arch,
                        "ubuntu" => Distro::Ubuntu,
                        "fedora" => Distro::Fedora,
                        "debian" => Distro::Debian,
                        "nixos" => Distro::NixOS,
                        _ => Distro::Other(release.name),
                    }
                } else {
                    Distro::Other("Linux".to_owned())
                }
            }
            "windows" => Distro::Windows,
            _ => Distro::Other(os.to_owned()),
        }
    }
}

fn read_boot_dir_for_kernels() -> Vec<PathBuf> {
    if std::env::consts::OS != "linux" {
        return Vec::new();
    }

    let mut candidates = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/boot") {
        for entry in entries.flatten() {
            let path = entry.path();
            let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if filename.starts_with("vmlinuz") || filename.starts_with("kernel-") {
                candidates.push(path);
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir("/lib/modules") {
        for entry in entries.flatten() {
            let path = entry.path();
            let kernel = path.join("vmlinuz");
            if kernel.exists() {
                candidates.push(kernel);
            }
            let fallback = path.join("vmlinuz.old");
            if fallback.exists() {
                candidates.push(fallback);
            }
        }
    }
    candidates
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsRelease {
    pub name: String,
    pub version: Option<String>,
    pub id: Option<String>,
    pub pretty_name: Option<String>,
}

fn strip_quotes(value: &str) -> String {
    value.trim().trim_matches('"').to_owned()
}

fn parse_os_release(content: &str) -> anyhow::Result<OsRelease> {
    let mut name = None;
    let mut version = None;
    let mut id = None;
    let mut pretty_name = None;

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            continue;
        };

        let value = strip_quotes(value.trim());
        match key {
            "NAME" => name = Some(value.clone()),
            "VERSION_ID" => version = Some(value.clone()),
            "ID" => id = Some(value.clone()),
            "PRETTY_NAME" => pretty_name = Some(value.clone()),
            _ => {}
        }
    }

    Ok(OsRelease {
        name: name.unwrap_or_else(|| "Linux".to_owned()),
        version,
        id,
        pretty_name,
    })
}

fn read_os_release() -> Option<OsRelease> {
    for path in ["/etc/os-release", "/usr/lib/os-release"] {
        let Ok(value) = std::fs::read_to_string(path) else { continue; };
        if let Ok(release) = parse_os_release(&value) {
            return Some(release);
        }
    }
    None
}

fn read_cpu_info() -> CpuInfo {
    let mut model = "Unknown CPU".to_owned();
    let mut cores = 0u32;
    let mut threads = 0u32;

    if let Ok(contents) = std::fs::read_to_string("/proc/cpuinfo") {
        let mut seen_core_count = false;
        for line in contents.lines() {
            if let Some(rest) = line.strip_prefix("model name") {
                let value = rest.split(':').nth(1).map(str::trim).unwrap_or("");
                if !value.is_empty() {
                    model = value.to_owned();
                }
            } else if let Some(rest) = line.strip_prefix("Hardware") {
                let value = rest.split(':').nth(1).map(str::trim).unwrap_or("");
                if !value.is_empty() {
                    model = value.to_owned();
                }
            }

            if line.starts_with("processor") {
                threads += 1;
            }

            if line.starts_with("cpu cores") && !seen_core_count {
                if let Some(value) = line.split(':').nth(1) {
                    let parsed = value.trim().parse::<u32>().unwrap_or(0);
                    if parsed > 0 {
                        cores = parsed;
                        seen_core_count = true;
                    }
                }
            }
        }

        if threads == 0 {
            threads = num_cpus::get_physical() as u32;
        }
        if cores == 0 {
            cores = threads.max(1);
        }
    }

    if model.is_empty() || model == "Unknown CPU" {
        model = std::env::consts::ARCH.to_owned();
    }

    CpuInfo {
        model,
        cores: cores.max(1),
        threads: threads.max(1),
    }
}

fn read_secure_boot_enabled() -> Option<bool> {
    let value = read_efi_variable("SecureBoot")?;
    value.first().map(|byte| *byte == 1)
}

fn read_efi_variable(variable_name: &str) -> Option<Vec<u8>> {
    let directory = std::fs::read_dir("/sys/firmware/efi/efivars").ok()?;
    for entry in directory.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(&format!("{variable_name}-")) {
            let bytes = std::fs::read(entry.path()).ok()?;
            // efivarfs prepends four bytes of EFI variable attributes.
            return bytes.get(4..).map(|payload| payload.to_vec());
        }
    }
    None
}

fn read_disk_info() -> anyhow::Result<Vec<DiskInfo>> {
    let output = std::process::Command::new("lsblk")
        .args(["--json", "--bytes", "--output", "NAME,TYPE,SIZE,MODEL,RM,FSTYPE,UUID,PARTUUID,PARTTYPE,LABEL,MOUNTPOINTS"])
        .output()?;
    if !output.status.success() {
        anyhow::bail!("lsblk failed: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let devices = value.get("blockdevices").and_then(|items| items.as_array()).cloned().unwrap_or_default();
    let mut disks = Vec::new();
    for device in devices {
        let kind = device.get("type").and_then(|v| v.as_str()).unwrap_or_default();
        if kind != "disk" {
            continue;
        }
        let name = device.get("name").and_then(|v| v.as_str()).unwrap_or_default();
        let children = device.get("children").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let mut partitions = Vec::new();
        for child in children {
            if child.get("type").and_then(|v| v.as_str()) != Some("part") {
                continue;
            }
            let child_name = child.get("name").and_then(|v| v.as_str()).unwrap_or_default();
            let fstype = child.get("fstype").and_then(|v| v.as_str()).unwrap_or_default();
            let parttype = child.get("parttype").and_then(|v| v.as_str()).unwrap_or_default();
            let uuid = child.get("uuid").and_then(|v| v.as_str()).unwrap_or_default();
            let partuuid = child.get("partuuid").and_then(|v| v.as_str()).unwrap_or_default();
            let mountpoints = child.get("mountpoints").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let mount_point = mountpoints.iter().filter_map(|v| v.as_str()).find(|v| !v.is_empty()).map(PathBuf::from);
            let is_efi_mount = mountpoints.iter().filter_map(|v| v.as_str()).any(|mount| matches!(mount.trim_end_matches('/'), "/boot/efi" | "/efi" | "/boot"));
            let is_fat = matches!(fstype.to_ascii_lowercase().as_str(), "vfat" | "fat" | "fat32" | "fat16");
            let is_esp = parttype.eq_ignore_ascii_case("c12a7328-f81f-11d2-ba4b-00a0c93ec93b") || (is_fat && is_efi_mount);
            partitions.push(PartitionInfo {
                device: if child_name.starts_with("/dev/") { child_name.to_owned() } else { format!("/dev/{child_name}") },
                partition_number: trailing_partition_number(child_name),
                size_bytes: json_size_to_bytes(child.get("size")),
                free_bytes: 0,
                filesystem: fstype.to_owned(),
                label: child.get("label").and_then(|v| v.as_str()).filter(|v| !v.is_empty()).map(str::to_owned),
                uuid: uuid.to_owned(),
                part_uuid: if partuuid.is_empty() { uuid.to_owned() } else { partuuid.to_owned() },
                is_esp,
                mount_point,
            });
        }
        let removable = device.get("rm").and_then(|v| v.as_bool()).unwrap_or(false);
        disks.push(DiskInfo {
            device: if name.starts_with("/dev/") { name.to_owned() } else { format!("/dev/{name}") },
            model: device.get("model").and_then(|v| v.as_str()).unwrap_or_default().trim().to_owned(),
            size_bytes: json_size_to_bytes(device.get("size")),
            type_: if removable { DiskType::Removable } else { DiskType::Disk },
            partitions,
        });
    }
    Ok(disks)
}

fn read_memory_info() -> MemoryInfo {
    let mut total_bytes = 0;
    let mut available_bytes = 0;

    if let Ok(contents) = std::fs::read_to_string("/proc/meminfo") {
        for line in contents.lines() {
            if let Some(value) = line.strip_prefix("MemTotal:") {
                total_bytes = parse_kib_value(value) * 1024;
            } else if let Some(value) = line.strip_prefix("MemAvailable:") {
                available_bytes = parse_kib_value(value) * 1024;
            }
        }
    }

    if total_bytes == 0 {
        total_bytes = 1;
    }
    if available_bytes == 0 {
        available_bytes = total_bytes;
    }

    MemoryInfo {
        total_bytes,
        available_bytes,
    }
}

fn parse_kib_value(line: &str) -> u64 {
    let value = line
        .split_whitespace()
        .nth(0)
        .and_then(|part| part.parse::<u64>().ok())
        .unwrap_or(0);
    value
}

fn detect_efi_mode_for_platform(os: &str) -> BootMode {
    if os != "linux" {
        return BootMode::Unknown;
    }

    if std::path::Path::new("/sys/firmware/efi").exists() {
        BootMode::Uefi
    } else {
        BootMode::Bios
    }
}

fn detect_refind_path() -> Option<PathBuf> {
    if std::env::consts::OS != "linux" {
        return None;
    }

    for candidate in [
        PathBuf::from("/boot/efi/EFI/refind"),
        PathBuf::from("/efi/EFI/refind"),
        PathBuf::from("/boot/EFI/refind"),
    ] {
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RefindConfig {
    pub timeout: u32,
    pub default_selection: String,
    /// Unrecognized directives and comments are retained so inspection does not discard them.
    pub extra_entries: Vec<String>,
    /// rEFInd expects a comma-separated list of tool names, not a boolean.
    pub show_tools: Vec<String>,
}

impl RefindConfig {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let mut config = Self::default();
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                config.extra_entries.push(line.to_owned());
                continue;
            }
            let mut tokens = trimmed.split_whitespace();
            let directive = tokens.next().unwrap_or_default();
            let value = trimmed.get(directive.len()..).unwrap_or_default().trim();
            match directive {
                "timeout" => match value.parse::<u32>() {
                    Ok(timeout) => config.timeout = timeout,
                    Err(_) => config.extra_entries.push(line.to_owned()),
                },
                "default_selection" => config.default_selection = strip_quotes(value),
                "showtools" => {
                    config.show_tools = value.split(',').map(str::trim).filter(|item| !item.is_empty()).map(str::to_owned).collect();
                }
                _ => {
                    // Preserve menuentry blocks and settings this version does not understand.
                    config.extra_entries.push(line.to_owned());
                }
            }
        }
        Ok(config)
    }

    pub fn validate(&self) -> anyhow::Result<Vec<String>> {
        let mut warnings = Vec::new();
        if self.timeout == 0 {
            warnings.push("Timeout is zero; the boot menu may not remain visible".to_owned());
        }
        if self.default_selection.trim().is_empty() {
            warnings.push("No default_selection is configured".to_owned());
        }
        for tool in &self.show_tools {
            if tool.contains('\n') || tool.contains('\r') {
                anyhow::bail!("showtools entries must not contain newline characters");
            }
        }
        Ok(warnings)
    }
}

impl std::fmt::Display for RefindConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "timeout {}", self.timeout)?;
        if !self.default_selection.is_empty() {
            writeln!(f, "default_selection {}", self.default_selection)?;
        }
        if !self.show_tools.is_empty() {
            writeln!(f, "showtools {}", self.show_tools.join(", "))?;
        }
        for entry in &self.extra_entries {
            writeln!(f, "{entry}")?;
        }
        Ok(())
    }
}

fn parse_efi_boot_order(output: &str) -> Vec<u16> {
    output.lines().find_map(|line| line.trim().strip_prefix("BootOrder:"))
        .map(|order| order.split(',').filter_map(|item| u16::from_str_radix(item.trim(), 16).ok()).collect())
        .unwrap_or_default()
}

fn parse_efibootmgr_output(output: &str) -> Vec<BootEntry> {
    output.lines().filter_map(|line| {
        let rest = line.trim().strip_prefix("Boot")?;
        let number_text = rest.get(..4)?;
        let boot_num = u16::from_str_radix(number_text, 16).ok()?;
        let mut details = rest.get(4..)?.trim_start();
        let is_active = details.starts_with('*');
        if is_active { details = details[1..].trim_start(); }
        let label = details.split(" HD(").next().unwrap_or(details).trim().to_owned();
        let path = details.find("File(").and_then(|start| {
            details[start + 5..].find(')').map(|end| details[start + 5..start + 5 + end].to_owned())
        }).unwrap_or_default();
        Some(BootEntry { boot_num, label, path, is_active })
    }).collect()
}

#[derive(Clone, Debug, Default)]
pub struct EspManager;

impl EspManager {
    pub fn new() -> Self { Self }

    pub async fn scan(&self) -> anyhow::Result<Vec<EspInfo>> {
        if std::env::consts::OS != "linux" {
            anyhow::bail!("ESP discovery is currently supported on Linux only");
        }
        let result = std::process::Command::new("lsblk")
            .args(["--json", "--bytes", "--output", "NAME,TYPE,SIZE,FSTYPE,UUID,PARTUUID,PARTTYPE,LABEL,MOUNTPOINTS"])
            .output()?;
        if !result.status.success() {
            anyhow::bail!("lsblk failed: {}", String::from_utf8_lossy(&result.stderr).trim());
        }
        scan_lsblk_esp(&String::from_utf8_lossy(&result.stdout))
    }

    pub async fn mount(&mut self, esp: &EspInfo, mount_point: &Path) -> anyhow::Result<()> {
        if std::env::consts::OS != "linux" { anyhow::bail!("Mounting ESPs is supported on Linux only"); }
        if esp.mount_point.as_deref() == Some(mount_point) {
            anyhow::bail!("ESP {} is already mounted at {}", esp.device, mount_point.display());
        }
        std::fs::create_dir_all(mount_point)?;
        let output = std::process::Command::new("mount").arg(&esp.device).arg(mount_point).output()?;
        if !output.status.success() {
            anyhow::bail!("mount failed: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }

    pub async fn unmount(&mut self, mount_point: &Path) -> anyhow::Result<()> {
        if std::env::consts::OS != "linux" { anyhow::bail!("Unmounting ESPs is supported on Linux only"); }
        let output = std::process::Command::new("umount").arg(mount_point).output()?;
        if !output.status.success() {
            anyhow::bail!("umount failed: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }

    pub async fn delete_boot_entry(&mut self, boot_num: u16) -> anyhow::Result<()> {
        if std::env::consts::OS != "linux" { anyhow::bail!("UEFI boot entry management is supported on Linux only"); }
        let exists = self.get_boot_entries().await?.iter().any(|entry| entry.boot_num == boot_num);
        if !exists { anyhow::bail!("UEFI boot entry Boot{:04X} does not exist", boot_num); }
        let output = std::process::Command::new("efibootmgr")
            .args(["--bootnum", &format!("{boot_num:04X}"), "--delete-bootnum"]).output()?;
        if !output.status.success() {
            anyhow::bail!("efibootmgr could not delete Boot{:04X}: {}", boot_num, String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }

    pub async fn get_boot_entries(&self) -> anyhow::Result<Vec<BootEntry>> {
        if std::env::consts::OS != "linux" { anyhow::bail!("UEFI boot entry discovery is supported on Linux only"); }
        let output = std::process::Command::new("efibootmgr").arg("-v").output()?;
        if !output.status.success() {
            anyhow::bail!("efibootmgr failed: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(parse_efibootmgr_output(&String::from_utf8_lossy(&output.stdout)))
    }

    pub async fn get_boot_order(&self) -> anyhow::Result<Vec<u16>> {
        if std::env::consts::OS != "linux" { anyhow::bail!("UEFI boot-order discovery is supported on Linux only"); }
        let output = std::process::Command::new("efibootmgr").output()?;
        if !output.status.success() {
            anyhow::bail!("efibootmgr failed: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(parse_efi_boot_order(&String::from_utf8_lossy(&output.stdout)))
    }

    pub async fn set_boot_order(&mut self, order: &[u16]) -> anyhow::Result<()> {
        if std::env::consts::OS != "linux" { anyhow::bail!("UEFI boot-order management is supported on Linux only"); }
        if order.is_empty() { anyhow::bail!("Boot order cannot be empty"); }
        let mut unique = std::collections::BTreeSet::new();
        if order.iter().any(|entry| !unique.insert(*entry)) { anyhow::bail!("Boot order contains duplicate entry numbers"); }
        let available = self.get_boot_entries().await?;
        for number in order {
            if !available.iter().any(|entry| entry.boot_num == *number) {
                anyhow::bail!("UEFI boot entry Boot{:04X} does not exist", number);
            }
        }
        let boot_order = order.iter().map(|number| format!("{number:04X}")).collect::<Vec<_>>().join(",");
        let output = std::process::Command::new("efibootmgr").args(["--bootorder", &boot_order]).output()?;
        if !output.status.success() {
            anyhow::bail!("efibootmgr could not set boot order: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct KernelManager;

fn initramfs_for_kernel(version: &str, kernel_path: &Path) -> (Vec<InitramfsEntry>, Option<PathBuf>) {
    let kernel_name = kernel_path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let flavor = kernel_name.strip_prefix("vmlinuz-").or_else(|| kernel_name.strip_prefix("kernel-")).unwrap_or(version);
    let candidates = [
        format!("initramfs-{version}.img"),
        format!("initramfs-{version}-fallback.img"),
        format!("initramfs-{flavor}.img"),
        format!("initramfs-{flavor}-fallback.img"),
        format!("initrd.img-{version}"),
        format!("initrd-{version}"),
    ];
    let mut entries = Vec::new();
    let mut fallback = None;
    for directory in [Path::new("/boot"), Path::new("/efi")] {
        for name in &candidates {
            let path = directory.join(name);
            if !path.is_file() || entries.iter().any(|entry: &InitramfsEntry| entry.path == path) { continue; }
            let size = std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0);
            let is_fallback = name.contains("fallback");
            let kind = if name.starts_with("initrd") { InitramfsType::Initrd } else { InitramfsType::Initramfs };
            if is_fallback { fallback = Some(path.clone()); }
            entries.push(InitramfsEntry { path, size, type_: kind });
        }
    }
    (entries, fallback)
}

impl KernelManager {
    pub fn new() -> Self {
        Self
    }

    pub async fn scan(&self) -> anyhow::Result<Vec<KernelInfo>> {
        let mut kernels = Vec::new();
        let os_release = read_os_release();
        let mut versions = std::collections::BTreeSet::new();

        if let Ok(entries) = std::fs::read_dir("/lib/modules") {
            for entry in entries.flatten() {
                if entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                    versions.insert(entry.file_name().to_string_lossy().to_string());
                }
            }
        }

        let mut seen = std::collections::BTreeSet::new();
        for version in versions {
            let vmlinuz = PathBuf::from("/lib/modules").join(&version).join("vmlinuz");
            if vmlinuz.exists() {
                seen.insert(vmlinuz.clone());
                let (initramfs, fallback_initramfs) = initramfs_for_kernel(&version, &vmlinuz);
                kernels.push(KernelInfo {
                    distro: os_release.as_ref().map(|r| r.name.clone()),
                    version: version.clone(),
                    architecture: std::env::consts::ARCH.to_owned(),
                    vmlinuz,
                    initramfs,
                    fallback_initramfs,
                    is_signed: None,
                });
            }
        }

        for candidate in read_boot_dir_for_kernels() {
            if seen.contains(&candidate) {
                continue;
            }
            let version = candidate
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("unknown")
                .replace("vmlinuz-", "");
            let (initramfs, fallback_initramfs) = initramfs_for_kernel(&version, &candidate);
            kernels.push(KernelInfo {
                distro: os_release.as_ref().map(|r| r.name.clone()),
                version: version.clone(),
                architecture: std::env::consts::ARCH.to_owned(),
                vmlinuz: candidate,
                initramfs,
                fallback_initramfs,
                is_signed: None,
            });
        }

        Ok(kernels)
    }
}

#[derive(Clone, Debug, Default)]
pub struct MokManager;

impl MokManager {
    pub fn new() -> Self { Self }

    pub async fn get_status(&self) -> anyhow::Result<SecureBootStatus> {
        let secure_boot = read_secure_boot_enabled();
        let setup_mode = read_efi_variable("SetupMode").and_then(|value| value.first().copied()).map(|value| value == 1);
        let state = if setup_mode == Some(true) {
            SecureBootState::SetupMode
        } else {
            match secure_boot {
                Some(true) => SecureBootState::Enabled,
                Some(false) => SecureBootState::Disabled,
                None => SecureBootState::Unknown,
            }
        };
        let mok_list = std::process::Command::new("mokutil").arg("--list-enrolled").output()
            .ok().filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).lines()
                .filter(|line| line.to_ascii_lowercase().contains("sha256 fingerprint"))
                .map(str::trim).map(str::to_owned).collect())
            .unwrap_or_default();
        Ok(SecureBootStatus {
            state,
            setup_mode,
            secure_boot_enabled: secure_boot,
            pk: read_efi_variable("PK").map(|_| "enrolled".to_owned()),
            kek: read_efi_variable("KEK").map(|_| vec!["present".to_owned()]).unwrap_or_default(),
            db: read_efi_variable("db").map(|_| vec!["present".to_owned()]).unwrap_or_default(),
            dbx: read_efi_variable("dbx").map(|_| vec!["present".to_owned()]).unwrap_or_default(),
            mok_list,
        })
    }

    pub async fn enroll_key(&self, key: &Path, _password: &str) -> anyhow::Result<()> {
        if std::env::consts::OS != "linux" { anyhow::bail!("MOK enrollment is supported on Linux only"); }
        if !key.is_file() { anyhow::bail!("MOK certificate does not exist: {}", key.display()); }
        let status = std::process::Command::new("mokutil").arg("--import").arg(key).status()?;
        if !status.success() { anyhow::bail!("mokutil --import failed; check the interactive prompt and system logs"); }
        Ok(())
    }

    pub async fn delete_key(&self, key: &Path, _password: &str) -> anyhow::Result<()> {
        if std::env::consts::OS != "linux" { anyhow::bail!("MOK deletion is supported on Linux only"); }
        if !key.is_file() { anyhow::bail!("MOK certificate does not exist: {}", key.display()); }
        let status = std::process::Command::new("mokutil").arg("--delete").arg(key).status()?;
        if !status.success() { anyhow::bail!("mokutil --delete failed; check the interactive prompt and system logs"); }
        Ok(())
    }

    pub async fn generate_mok_key(&self, output_dir: &Path, name: &str) -> anyhow::Result<(PathBuf, PathBuf)> {
        if std::env::consts::OS != "linux" { anyhow::bail!("MOK generation is supported on Linux only"); }
        let safe_name: String = name.chars().filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')).collect();
        if safe_name.is_empty() || safe_name == "." || safe_name == ".." { anyhow::bail!("Key name must contain letters or numbers"); }
        std::fs::create_dir_all(output_dir)?;
        let private_key = output_dir.join(format!("{safe_name}.key"));
        let certificate = output_dir.join(format!("{safe_name}.der"));
        let subject = format!("/CN={safe_name}");
        let output = std::process::Command::new("openssl")
            .args(["req", "-new", "-x509", "-newkey", "rsa:2048", "-keyout"])
            .arg(&private_key)
            .args(["-outform", "DER", "-out"])
            .arg(&certificate)
            .args(["-nodes", "-days", "3650", "-subj", &subject])
            .output()?;
        if !output.status.success() {
            anyhow::bail!("OpenSSL key generation failed: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok((private_key, certificate))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SbctlManager;

impl SbctlManager {
    pub fn new() -> Self { Self }

    pub async fn is_available(&self) -> bool {
        std::process::Command::new("sbctl").arg("--version").output()
            .map(|output| output.status.success()).unwrap_or(false)
    }

    pub async fn get_status(&self) -> anyhow::Result<SbctlStatus> {
        let output = std::process::Command::new("sbctl").arg("status").output()?;
        if !output.status.success() { anyhow::bail!("sbctl status failed: {}", String::from_utf8_lossy(&output.stderr).trim()); }
        let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
        Ok(SbctlStatus {
            installed: text.lines().any(|line| line.contains("installed") && !line.contains("not installed") && !line.contains("✘")),
            setup_mode: text.lines().any(|line| line.contains("setup mode") && (line.contains("enabled") || line.contains("true"))),
            secure_boot: text.lines().any(|line| line.contains("secure boot") && (line.contains("enabled") || line.contains("true"))),
        })
    }

    pub async fn enroll_keys(&self) -> anyhow::Result<()> {
        let output = std::process::Command::new("sbctl").arg("enroll-keys").output()?;
        if !output.status.success() { anyhow::bail!("sbctl enroll-keys failed: {}", String::from_utf8_lossy(&output.stderr).trim()); }
        Ok(())
    }

    pub async fn create_keys(&self) -> anyhow::Result<()> {
        let output = std::process::Command::new("sbctl").arg("create-keys").output()?;
        if !output.status.success() { anyhow::bail!("sbctl create-keys failed: {}", String::from_utf8_lossy(&output.stderr).trim()); }
        Ok(())
    }

    pub async fn sign_file(&self, file: &Path) -> anyhow::Result<()> {
        if !file.is_file() { anyhow::bail!("File to sign does not exist: {}", file.display()); }
        let output = std::process::Command::new("sbctl").arg("sign").arg("--save").arg(file).output()?;
        if !output.status.success() { anyhow::bail!("sbctl sign failed: {}", String::from_utf8_lossy(&output.stderr).trim()); }
        Ok(())
    }

    pub async fn verify_file(&self, file: &Path) -> anyhow::Result<bool> {
        if !file.is_file() { anyhow::bail!("File to verify does not exist: {}", file.display()); }
        let output = std::process::Command::new("sbctl").arg("verify").arg(file).output()?;
        Ok(output.status.success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_valid_structure() {
        let cfg = RefindConfig::default();
        assert_eq!(cfg.timeout, 0);
        assert!(cfg.default_selection.is_empty());
        assert!(cfg.show_tools.is_empty());
    }

    #[test]
    fn distro_detector_reports_known_platform() {
        let distro = DistroDetector::detect();
        assert!(matches!(
            distro,
            Distro::Arch
                | Distro::Ubuntu
                | Distro::Fedora
                | Distro::Debian
                | Distro::NixOS
                | Distro::Windows
                | Distro::Other(_)
        ));
    }

    #[test]
    fn os_release_parser_reads_name_and_version() {
        let content = "NAME=\"Fedora Linux\"\nVERSION_ID=\"40\"\nID=fedora\nPRETTY_NAME=\"Fedora Linux 40 (Forty)\"\n";

        let parsed = parse_os_release(content).unwrap();
        assert_eq!(parsed.name, "Fedora Linux");
        assert_eq!(parsed.version, Some("40".to_owned()));
        assert_eq!(parsed.id, Some("fedora".to_owned()));
    }

    #[test]
    fn lsblk_parser_detects_esp_entries() {
        let json = r#"{
            "blockdevices": [
                {
                    "name": "nvme0n1p1",
                    "type": "part",
                    "size": "536870912",
                    "fstype": "vfat",
                    "parttype": "c12a7328-f81f-11d2-ba4b-00a0c93ec93b",
                    "uuid": "1234",
                    "partuuid": "abcd-ef01",
                    "label": "EFI",
                    "mountpoints": ["/boot/efi"]
                },
                {
                    "name": "nvme0n1p2",
                    "type": "part",
                    "size": "107374182400",
                    "fstype": "ext4",
                    "uuid": "5678",
                    "mountpoints": ["/"]
                }
            ]
        }"#;

        let esps = scan_lsblk_esp(json).unwrap();
        assert_eq!(esps.len(), 1);
        assert_eq!(esps[0].device, "/dev/nvme0n1p1");
        assert!(esps[0].is_system_esp);
        assert_eq!(esps[0].part_uuid, "abcd-ef01");
        assert_eq!(esps[0].partition_number, 1);
    }

    #[test]
    fn size_parser_handles_decimal_and_byte_values() {
        assert_eq!(parse_size_to_bytes("1.5G"), 1_610_612_736);
        assert_eq!(parse_size_to_bytes("536870912"), 536_870_912);
        assert_eq!(json_size_to_bytes(Some(&serde_json::json!(536870912u64))), 536_870_912);
        assert_eq!(parse_size_to_bytes("unknown"), 0);
    }

    #[test]
    fn trailing_partition_number_supports_sata_and_nvme_names() {
        assert_eq!(trailing_partition_number("sda12"), 12);
        assert_eq!(trailing_partition_number("nvme0n1p3"), 3);
    }

    #[test]
    fn efibootmgr_parser_reads_entries_and_active_marker() {
        let output = "BootCurrent: 0002\nBootOrder: 0002,0001\nBoot0001 Windows Boot Manager HD(1,GPT,abcd)/File(\\EFI\\Microsoft\\Boot\\bootmgfw.efi)\nBoot0002* Linux Boot Manager HD(1,GPT,ef01)/File(\\EFI\\refind\\refind_x64.efi)\n";
        let entries = parse_efibootmgr_output(output);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].boot_num, 1);
        assert_eq!(entries[0].label, "Windows Boot Manager");
        assert_eq!(entries[1].boot_num, 2);
        assert!(entries[1].is_active);
        assert!(entries[1].path.contains("refind_x64.efi"));
        assert_eq!(parse_efi_boot_order(output), vec![2, 1]);
    }

    #[test]
    fn non_linux_platforms_report_unknown_boot_mode() {
        assert_eq!(detect_efi_mode_for_platform("windows"), BootMode::Unknown);
    }
}
