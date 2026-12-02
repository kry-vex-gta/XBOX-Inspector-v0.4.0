//! Runtime module profiles used by the single-process launch orchestrator.
//!
//! A profile selects an adapted engine-core policy. It does not create a
//! second game process or a second window; the selected identity is exported
//! to the child and recorded in the launch evidence.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleProfile {
    Xmem,
    Mandy,
    ReVIctory,
    Leila,
    VictoryAmd,
    Unified,
}

impl ModuleProfile {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().replace(['_', '-'], "").as_str() {
            "xmem" | "victoryxmem" => Some(Self::Xmem),
            "mandy" => Some(Self::Mandy),
            "revictory" => Some(Self::ReVIctory),
            "leila" => Some(Self::Leila),
            "victoryamd" | "amd" => Some(Self::VictoryAmd),
            "unified" | "all" => Some(Self::Unified),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Xmem => "xmem",
            Self::Mandy => "mandy",
            Self::ReVIctory => "revictory",
            Self::Leila => "leila",
            Self::VictoryAmd => "victory-amd",
            Self::Unified => "unified",
        }
    }

    pub const fn source(self) -> &'static str {
        match self {
            Self::Xmem => "VIctory-xmem",
            Self::Mandy => "mandy",
            Self::ReVIctory => "ReVIctory",
            Self::Leila => "Leila",
            Self::VictoryAmd => "victory-amd",
            Self::Unified => "local-consolidated-engine",
        }
    }

    pub const fn components(self) -> &'static [&'static str] {
        match self {
            Self::Xmem => &["page-residency", "dirty-pages", "upload-budget"],
            Self::Mandy => &["d3d12-queue", "resource-lifetime", "descriptor-policy"],
            Self::ReVIctory => &["frame-pacing", "device-diagnostics", "streaming-lifetime"],
            Self::Leila => &["pipeline-prewarm", "cache-policy", "stage-diagnostics"],
            Self::VictoryAmd => &["neutral-pacing", "vram-budget", "amd-profile"],
            Self::Unified => &["all-adapted-engine-core-components"],
        }
    }

    pub const fn gpu_profile(self) -> &'static str {
        match self {
            Self::VictoryAmd => "amd",
            _ => "nvidia",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ModuleProfile;

    #[test]
    fn profile_aliases_are_stable() {
        assert_eq!(
            ModuleProfile::parse("VIctory-xmem"),
            Some(ModuleProfile::Xmem)
        );
        assert_eq!(
            ModuleProfile::parse("victory_amd"),
            Some(ModuleProfile::VictoryAmd)
        );
        assert_eq!(ModuleProfile::parse("all"), Some(ModuleProfile::Unified));
        assert_eq!(ModuleProfile::Xmem.source(), "VIctory-xmem");
    }
}
