//! Shared by the compiler and standalone host. One workgroup executes
//! interleaved 128-word tiles with one additional fault word per tile on each page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DigitDispatch {
    depth: u32,
    tiles: u32,
    start: u32,
    pages: u32,
}

impl DigitDispatch {
    pub fn new(depth: u32, tiles: u32, start: u32) -> Option<Self> {
        if !(7..=22).contains(&depth)
            || !matches!(tiles, 1 | 2 | 4 | 8)
            || start > depth - 7
            || tiles > 1 << (depth - 7)
        {
            return None;
        }
        Some(Self {
            depth,
            tiles,
            start,
            pages: 1,
        })
    }

    pub fn alternating(self) -> Self {
        Self { pages: 2, ..self }
    }

    pub fn threads(self) -> u32 {
        64 * self.tiles
    }
    pub fn words(self) -> u32 {
        2 * self.threads()
    }
    pub fn groups(self) -> u32 {
        (1 << self.depth) / self.words()
    }
    pub fn shared_bytes(self) -> u32 {
        4 * self.pages * (self.words() + self.tiles)
    }

    // Keep the launch record in the same artifact as the shader. It is
    // a compatibility check between trusted builds, not authentication.
    pub fn header(self) -> String {
        format!(
            "// fe-digit-v1 {} {} {} {} {} {}\n",
            self.depth,
            self.tiles,
            self.start,
            self.threads(),
            self.groups(),
            self.shared_bytes()
        )
    }

    pub fn check(
        self,
        source: &str,
        max_threads: u32,
        max_groups: u32,
        max_shared: u32,
    ) -> Result<u32, &'static str> {
        if !source.starts_with(&self.header()) {
            return Err("stale exchange descriptor");
        }
        if self.threads() > max_threads
            || self.groups() > max_groups
            || self.shared_bytes() > max_shared
        {
            return Err("exchange exceeds enabled device limits");
        }
        Ok(self.groups())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dispatch_contract() {
        let plan = DigitDispatch::new(22, 4, 9).unwrap();
        let record = plan.header();
        let alt = plan.alternating();
        assert_eq!(alt.check(&alt.header(), 256, 8192, 4128), Ok(8192));
        assert!(alt.check(&alt.header(), 256, 8192, 4127).is_err());
        assert!(plan.check(&alt.header(), 256, 8192, 4128).is_err());
        assert!(alt.check(&record, 256, 8192, 4128).is_err());
        assert_eq!(plan.check(&record, 256, 8192, 2064), Ok(8192));
        for (t, g, b) in [(255, 8192, 2064), (256, 8191, 2064), (256, 8192, 2063)] {
            assert!(plan.check(&record, t, g, b).is_err());
        }
        for (d, t, s) in [(21, 4, 9), (22, 2, 9), (22, 4, 0)] {
            assert!(
                DigitDispatch::new(d, t, s)
                    .unwrap()
                    .check(&record, 512, 65535, 16384)
                    .is_err()
            );
        }
        for (d, t, s) in [(6, 1, 0), (7, 2, 0), (22, 0, 9), (22, 4, 16), (32, 1, 0)] {
            assert!(DigitDispatch::new(d, t, s).is_none());
        }
    }
}
