//! Test-only interpretation of a finite map. Only the public known-answer fixture crosses
//! this pipe. A returned batch is usable only after the browser reports a complete read.
use super::{State, keccak_f1600, vector};
use std::{
    cell::{Cell, RefCell},
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn check(shader: &Path) {
    let transport =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demos/sphincs/check/browser.mjs");
    let mut child = Command::new("node")
        .arg(transport)
        .arg(shader)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start local WebGPU test");
    let pipe = RefCell::new((child.stdin.take().unwrap(), child.stdout.take().unwrap()));
    let count = Cell::new(0usize);
    let batches = Cell::new(0usize);
    let run = |states: &mut [State]| {
        let (tx, rx) = &mut *pipe.borrow_mut();
        assert!((1..=16384).contains(&states.len()));
        let mut data: Vec<u8> = states
            .iter()
            .flatten()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        tx.write_all(&(states.len() as u32).to_le_bytes()).unwrap();
        tx.write_all(&data).unwrap();
        rx.read_exact(&mut data).expect("complete WebGPU reply");
        for (state, encoded) in states.iter_mut().zip(data.as_chunks::<200>().0) {
            let expected = keccak_f1600(*state);
            for (lane, bytes) in state.iter_mut().zip(encoded.as_chunks::<8>().0) {
                *lane = u64::from_le_bytes(*bytes);
            }
            assert_eq!(
                *state, expected,
                "WebGPU map differs from pointwise permutation"
            );
        }
        count.set(count.get() + states.len());
        batches.set(batches.get() + 1);
    };
    vector::check(|state| *state = keccak_f1600(*state), run);
    assert_eq!((batches.get(), count.get()), (31, 67_374));
    drop(pipe);
    assert!(child.wait().unwrap().success());
    println!(
        "WebGPU checked {} permutations in {} batches",
        count.get(),
        batches.get()
    );
}
