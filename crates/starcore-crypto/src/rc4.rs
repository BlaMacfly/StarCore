//! RC4 stream cipher of the STS connection (NexusForever's `Arc4Provider`), keyed with the SRP6 session key.

#[derive(Clone)]
pub struct Rc4 {
    i: u8,
    j: u8,
    s: [u8; 256],
}

impl std::fmt::Debug for Rc4 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // the state is key material
        f.debug_struct("Rc4").finish_non_exhaustive()
    }
}

impl Rc4 {
    /// Panics if `key` is empty.
    pub fn new(key: &[u8]) -> Self {
        assert!(!key.is_empty(), "RC4 key must not be empty");
        let mut s = [0u8; 256];
        for (i, v) in s.iter_mut().enumerate() {
            *v = i as u8;
        }
        let mut j = 0u8;
        for i in 0..256 {
            j = j.wrapping_add(key[i % key.len()]).wrapping_add(s[i]);
            s.swap(i, j as usize);
        }
        Self { i: 0, j: 0, s }
    }

    /// Encrypts or decrypts (the same operation) `data` in place, advancing the key stream.
    pub fn apply(&mut self, data: &mut [u8]) {
        for byte in data {
            self.i = self.i.wrapping_add(1);
            self.j = self.j.wrapping_add(self.s[self.i as usize]);
            self.s.swap(self.i as usize, self.j as usize);
            let index = self.s[self.i as usize].wrapping_add(self.s[self.j as usize]);
            *byte ^= self.s[index as usize];
        }
    }
}
