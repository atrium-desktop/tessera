use std::process::Child;

pub(super) struct Probe(pub(super) Child);

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
