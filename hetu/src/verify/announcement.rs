use biodivine_lib_bdd::Bdd;

/// A packet space announced to a neighbor, with its count (1 = verified to reach).
#[derive(Clone)]
pub struct Announcement {
    predicate: Bdd,
    count: i32,
}

impl Announcement {
    pub fn new(predicate: Bdd, count: i32) -> Self {
        Announcement { predicate, count }
    }

    pub fn predicate(&self) -> &Bdd {
        &self.predicate
    }

    pub fn count(&self) -> i32 {
        self.count
    }
}
