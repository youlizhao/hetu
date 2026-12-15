use crate::verify::announcement::Announcement;
use biodivine_lib_bdd::Bdd;

/// An announcement in flight: the device that sent it and what it announces.
#[derive(Clone)]
pub struct Ctx {
    device_name: String,
    announcement: Announcement,
}

impl Ctx {
    pub fn new(device_name: String, predicate: Bdd, count: i32) -> Self {
        Ctx {
            device_name,
            announcement: Announcement::new(predicate, count),
        }
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    pub fn announcement(&self) -> &Announcement {
        &self.announcement
    }
}
