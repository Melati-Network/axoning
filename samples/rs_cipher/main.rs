mod cipher;

fn main() {
    let c = cipher::Cipher::new(7);
    let total = cipher::fold_sum(6);
    println!("{}", cipher::format_tag("  axon-rs  "));
    println!("{}", c.mix(total));
}
