mod tide;

use tide::{M2, S2, Station};

fn main() {
    let brest = Station { name: "Brest".into(), waves: vec![M2, S2] };
    println!("{}: {:.2} m", brest.name, brest.height(0.0));
    println!("high water in {:.1} h", brest.next_high(0.0));
}
