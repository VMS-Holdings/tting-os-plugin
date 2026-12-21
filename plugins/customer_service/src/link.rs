//! What a section can reach: the app (`host.*`) and the other sections.
use crate::host::Host;
use crate::hub::Hub;
use crate::rpc::{USER_ERROR, scoped};
use serde_json::Value;
use std::ops::Deref;
use std::sync::{Arc, Weak};

pub struct Link {
    section: &'static str,
    host: Arc<Host>,
    hub: Weak<Hub>,
}

impl Link {
    pub fn new(section: &'static str, host: Arc<Host>, hub: Weak<Hub>) -> Self {
        Link { section, host, hub }
    }

    #[cfg(test)]
    pub fn alone(section: &'static str) -> Self {
        Link {
            section,
            host: Arc::new(Host::new()),
            hub: Weak::new(),
        }
    }

    /// `method` of another section. The message keeps that section's name (`data.error.no_metric`).
    pub fn call(&self, section: &str, method: &str, args: Value) -> Result<Value, String> {
        let hub = self.hub.upgrade().ok_or("shutting down")?;
        hub.call(section, method, &args).map_err(|(code, m)| {
            if code == USER_ERROR {
                scoped(section, m)
            } else {
                format!("{section}.error.internal")
            }
        })
    }

    /// An app notice from this section's `notice.*` texts.
    pub fn notice(&self, key: &str, vars: Value, level: &str) {
        self.host
            .notify(&format!("{}.{key}", self.section), vars, level);
    }
}

impl Deref for Link {
    type Target = Host;
    fn deref(&self) -> &Host {
        &self.host
    }
}
