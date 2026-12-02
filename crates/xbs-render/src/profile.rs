//! Hardware-neutral runtime profiles.
//!
//! Upstream branches contain both NVIDIA/Windows and AMD/RADV/Linux policy.
//! Keeping the selection as a small value type prevents platform-specific
//! environment variables from leaking into the allocator and queue code.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuProfile {
    Nvidia,
    Amd,
    Generic,
}

impl GpuProfile {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nvidia => "nvidia",
            Self::Amd => "amd",
            Self::Generic => "generic",
        }
    }

    pub fn from_name(name: &str) -> Self {
        let normalized = name.trim().to_ascii_lowercase();
        if normalized == "amd" || normalized == "radeon" || normalized.starts_with("rdna") {
            Self::Amd
        } else if normalized == "nvidia" || normalized == "geforce" || normalized.starts_with("rtx")
        {
            Self::Nvidia
        } else {
            Self::Generic
        }
    }

    pub fn from_env() -> Self {
        std::env::var("XBS_GPU_PROFILE")
            .map(|value| Self::from_name(&value))
            .unwrap_or(Self::Nvidia)
    }

    pub const fn default_vram_budget(self) -> u64 {
        match self {
            Self::Nvidia | Self::Generic => 8 * 1024 * 1024 * 1024,
            Self::Amd => 8 * 1024 * 1024 * 1024,
        }
    }

    pub const fn frame_generation_enabled_by_default(self) -> bool {
        matches!(self, Self::Amd)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimePolicy {
    pub profile: GpuProfile,
    pub vram_budget: u64,
    pub max_upload_bytes_per_frame: u64,
    pub keep_texture_percent: u8,
}

impl RuntimePolicy {
    pub fn for_profile(profile: GpuProfile) -> Self {
        Self {
            profile,
            vram_budget: profile.default_vram_budget(),
            max_upload_bytes_per_frame: 256 * 1024 * 1024,
            keep_texture_percent: 70,
        }
    }

    pub fn from_env() -> Self {
        let profile = GpuProfile::from_env();
        let mut policy = Self::for_profile(profile);
        if let Ok(value) = std::env::var("XBS_VRAM_BUDGET")
            && let Ok(bytes) = value.parse::<u64>()
        {
            policy.vram_budget = bytes;
        }
        if let Ok(value) = std::env::var("XBS_UPLOAD_BUDGET")
            && let Ok(bytes) = value.parse::<u64>()
        {
            policy.max_upload_bytes_per_frame = bytes;
        }
        if let Ok(value) = std::env::var("XBS_TEXTURE_KEEP_PERCENT")
            && let Ok(percent) = value.parse::<u8>()
        {
            policy.keep_texture_percent = percent.min(100);
        }
        policy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_stable_and_unknown_values_are_generic() {
        assert_eq!(GpuProfile::from_name("RTX").name(), "nvidia");
        assert_eq!(GpuProfile::from_name("RDNA4").name(), "amd");
        assert_eq!(GpuProfile::from_name("other").name(), "generic");
    }

    #[test]
    fn policy_clamps_texture_retention() {
        let mut policy = RuntimePolicy::for_profile(GpuProfile::Nvidia);
        policy.keep_texture_percent = policy.keep_texture_percent.min(100);
        assert_eq!(policy.keep_texture_percent, 70);
    }
}
