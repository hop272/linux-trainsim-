//! OpenRails / MSTS content loading. Filled in by the compatibility stage.

use crate::route::TrackPath;
use std::path::Path;

/// Load an OpenRails route folder as a track for driving.
pub fn load_route_track(folder: &Path) -> Result<TrackPath, String> {
    Err(format!(
        "OpenRails route loading is not ready yet ({})",
        folder.display()
    ))
}
