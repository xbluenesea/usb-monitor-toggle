//! Turn external monitors on/off by changing the Windows display topology.
//!
//! Disabling a monitor removes its path from the active topology; enabling
//! re-activates the recorded inactive path. The primary display is never touched.

use serde::{Deserialize, Serialize};
/// DISPLAYCONFIG_PATH_ACTIVE (not exported as a constant by the windows crate).
const DISPLAYCONFIG_PATH_ACTIVE: u32 = 0x1;
/// DISPLAYCONFIG_PATH_MODE_IDX_INVALID
const DISPLAYCONFIG_PATH_MODE_IDX_INVALID: u32 = 0xFFFF_FFFF;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_PATH_INFO, GetDisplayConfigBufferSizes, QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS,
    QueryDisplayConfig, SDC_ALLOW_PATH_ORDER_CHANGES, SDC_APPLY, SDC_TOPOLOGY_EXTEND,
    SDC_TOPOLOGY_SUPPLIED, SetDisplayConfig,
};

/// Identifies one monitor path (adapter LUID + target id) across runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathKey {
    pub adapter_low: u32,
    pub adapter_high: i32,
    pub target_id: u32,
}

impl PathKey {
    fn of(path: &DISPLAYCONFIG_PATH_INFO) -> Self {
        Self {
            adapter_low: path.targetInfo.adapterId.LowPart,
            adapter_high: path.targetInfo.adapterId.HighPart,
            target_id: path.targetInfo.id,
        }
    }
}

/// Result of inspecting the current topology.
pub struct Topology {
    /// Currently active paths (external monitors and primary).
    pub active: Vec<DISPLAYCONFIG_PATH_INFO>,
    /// Keys of active external (non-primary) paths.
    pub external_active: Vec<PathKey>,
}

fn is_primary_source(modes: &[DISPLAYCONFIG_MODE_INFO], path: &DISPLAYCONFIG_PATH_INFO) -> bool {
    let idx = unsafe { path.sourceInfo.Anonymous.modeInfoIdx } as usize;
    let Some(mode) = modes.get(idx) else {
        return false;
    };
    if mode.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
        return false;
    }
    let pos = unsafe { mode.Anonymous.sourceMode.position };
    pos.x == 0 && pos.y == 0
}

fn query(flags: windows::Win32::Devices::Display::QUERY_DISPLAY_CONFIG_FLAGS)
-> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>), String> {
    unsafe {
        let mut num_paths = 0u32;
        let mut num_modes = 0u32;
        let err = GetDisplayConfigBufferSizes(flags, &mut num_paths, &mut num_modes);
        if err.is_err() {
            return Err(format!("GetDisplayConfigBufferSizes failed: {err:?}"));
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); num_paths as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); num_modes as usize];
        let err = QueryDisplayConfig(
            flags,
            &mut num_paths,
            paths.as_mut_ptr(),
            &mut num_modes,
            modes.as_mut_ptr(),
            None,
        );
        if err.is_err() {
            return Err(format!("QueryDisplayConfig failed: {err:?}"));
        }
        paths.truncate(num_paths as usize);
        modes.truncate(num_modes as usize);
        Ok((paths, modes))
    }
}

/// Read the current active topology.
pub fn topology() -> Result<Topology, String> {
    let (paths, modes) = query(QDC_ONLY_ACTIVE_PATHS)?;
    let active: Vec<_> = paths
        .into_iter()
        .filter(|p| p.flags & DISPLAYCONFIG_PATH_ACTIVE != 0)
        .collect();
    let external_active = active
        .iter()
        .filter(|p| !is_primary_source(&modes, p))
        .map(PathKey::of)
        .collect();
    Ok(Topology {
        active,
        external_active,
    })
}

fn apply(paths: &[DISPLAYCONFIG_PATH_INFO]) -> Result<(), String> {
    // Topology-supplied mode: Windows must compute the modes itself, so the
    // mode indices in each path must be DISPLAYCONFIG_PATH_MODE_IDX_INVALID.
    let mut paths = paths.to_vec();
    for p in paths.iter_mut() {
        p.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        p.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    }
    let err = unsafe {
        SetDisplayConfig(
            Some(&paths),
            None,
            SDC_APPLY | SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES,
        )
    };
    if err != 0 {
        return Err(format!("SetDisplayConfig failed: {err}"));
    }
    Ok(())
}

/// Turn off all external (non-primary) active monitors.
/// Returns the keys of the monitors that were turned off.
pub fn disable_externals() -> Result<Vec<PathKey>, String> {
    let (paths, modes) = query(QDC_ONLY_ACTIVE_PATHS)?;
    let mut disabled = Vec::new();
    let mut remaining = Vec::new();
    for p in paths.into_iter().filter(|p| p.flags & DISPLAYCONFIG_PATH_ACTIVE != 0) {
        if is_primary_source(&modes, &p) {
            remaining.push(p);
        } else {
            disabled.push(PathKey::of(&p));
        }
    }
    crate::state::log(&format!(
        "disable_externals: to_disable={:?} keep={}",
        disabled,
        remaining.len()
    ));
    if disabled.is_empty() {
        return Ok(disabled);
    }
    if remaining.is_empty() {
        return Err("primary display not found; refusing to disable".into());
    }
    let r = apply(&remaining);
    crate::state::log(&format!("disable_externals: apply -> {r:?}"));
    r?;
    Ok(disabled)
}

/// Re-activate the monitors identified by `keys`.
/// Monitors that are not found in the all-paths list are ignored.
pub fn enable_keys(keys: &[PathKey]) -> Result<(), String> {
    let (mut paths, _modes) = query(QDC_ALL_PATHS)?;
    for p in paths.iter_mut() {
        if keys.contains(&PathKey::of(p)) {
            p.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        }
    }
    let active: Vec<_> = paths
        .into_iter()
        .filter(|p| p.flags & DISPLAYCONFIG_PATH_ACTIVE != 0)
        .collect();
    match apply(&active) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Re-activating the exact path failed; fall back to the standard "Extend"
            // topology (same as Win+P > Extend), which turns on every connected display.
            crate::state::log(&format!("enable_keys: path apply failed ({e}), using Extend"));
            let err = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
            if err != 0 {
                return Err(format!("{e}; Extend fallback failed: {err}"));
            }
            Ok(())
        }
    }
}
