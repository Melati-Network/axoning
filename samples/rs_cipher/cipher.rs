pub struct Cipher {
    pub shift: i64,
}

impl Cipher {
    pub fn new(shift: i64) -> Cipher {
        Cipher { shift: shift }
    }

    pub fn mix(&self, x: i64) -> i64 {
        x + self.shift * 3
    }
}

pub fn fold_sum(n: i64) -> i64 {
    let mut acc: i64 = 0;
    for i in 0..n {
        acc += i;
    }
    acc
}

pub fn format_tag(raw: &str) -> String {
    raw.trim().to_uppercase()
}
