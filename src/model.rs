use serde::Serialize;

/// One entry from the Windows "installed apps" registry lists.
#[derive(Debug, Clone, Default, Serialize)]
pub struct App {
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// Install folder, if Windows recorded one or it could be worked out safely.
    pub install_dir: Option<String>,
    pub uninstall_command: String,
    /// The DisplayIcon value: a file, with an icon index after a comma.
    pub display_icon: String,
    /// Full registry path of the uninstall entry. Empty when scanning by name only.
    pub registry_key: String,
}

/// How sure we are that something belongs to the program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    #[default]
    /// It is, or points into, the program's own install folder.
    Certain,
    /// Its name is exactly the program's name.
    Likely,
    /// A weaker match, a shared item, or something that may hold personal files.
    Check,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Folder,
    File,
    Shortcut,
    RegistryKey,
    RegistryValue,
    Service,
    ScheduledTask,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Folder => "Folder",
            Kind::File => "File",
            Kind::Shortcut => "Shortcut",
            Kind::RegistryKey => "Registry key",
            Kind::RegistryValue => "Registry value",
            Kind::Service => "Service",
            Kind::ScheduledTask => "Scheduled task",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Finding {
    pub kind: Kind,
    pub confidence: Confidence,
    pub location: String,
    /// The value's name, for registry values only.
    pub value: Option<String>,
    pub reason: String,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub app: App,
    pub findings: Vec<Finding>,
    /// Places that could not be read, and other limits of this scan.
    pub notes: Vec<String>,
}
