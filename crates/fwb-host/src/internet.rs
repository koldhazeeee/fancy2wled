//! The releases, fetched from wherever `--releases` points (a PC test serves them itself).

use std::io::Read;
use std::time::Duration;

use fwb_app::online::Internet;

pub(crate) struct Web;

impl Internet for Web {
    fn open(&self, url: &str) -> Result<Box<dyn Read + '_>, String> {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(120)))
            .build();
        let response = ureq::Agent::from(config)
            .get(url)
            .call()
            .map_err(|e| format!("Could not fetch {url}: {e}"))?;
        Ok(Box::new(response.into_body().into_reader()))
    }
}
