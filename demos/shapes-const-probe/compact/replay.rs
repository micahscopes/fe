#[path = "../../../crates/gpu/tests/common/device.rs"]
mod device;
use std::collections::BTreeMap;
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    for (name, n) in [("b65536", 65536usize), ("mixed22", 1 << 22)] {
        let code = std::fs::read_to_string(format!("{dir}/{name}.wgsl")).unwrap();
        let mut x = vec![1; n];
        x[1] = 2;
        let stage = |x: Vec<u32>, params: Vec<u32>, groups: usize| {
            let buffers = BTreeMap::from([(0, x), (1, vec![0xdeadbeef; n + 2]), (2, params)]);
            let r = device::run_stage(&code, &buffers, 1, groups as u32, true);
            assert_eq!(r.status, Some(0));
            assert_eq!(r.output[n + 1], 0xdeadbeef);
            println!("{} {name} {groups}", r.adapter);
            r.output
        };
        let mut table = stage(x.clone(), vec![u32::MAX], n / 128);
        table[n + 1] = 4;
        for d in (0..n.ilog2()).step_by(2) {
            table[0] = d;
            x = stage(x, table.clone(), n / 256);
            assert_eq!(x[n], 0xdeadbeef);
            x.truncate(n);
        }
        let p = 2013265921u64;
        let mut root = 31u64;
        for _ in n.ilog2()..27 {
            root = root * root % p;
        }
        root = (0..15).fold(1, |a, _| a * root % p);
        let mut w = 1;
        for (i, y) in x.into_iter().enumerate() {
            assert_eq!(y, if i == 0 { n as u32 + 1 } else { w as u32 }, "{i}");
            w = w * root % p;
        }
        println!("{name} checked {n}");
    }
}
