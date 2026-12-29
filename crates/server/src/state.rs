use std::path::PathBuf;

use crate::auth::RateLimiter;
use crate::config::Config;
use crate::db::Db;
use crate::hub::Hub;
use crate::voice::Voice;

pub struct AppState {
    pub config: Config,
    pub db: Db,
    pub hub: Hub,
    pub limiter: RateLimiter,
    pub voice: Voice,
}

impl AppState {
    pub fn files_dir(&self) -> PathBuf {
        self.config.data_dir.join("files")
    }
}
