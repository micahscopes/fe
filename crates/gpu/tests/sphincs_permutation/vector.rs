//! Public standard-profile vector test_python_key0_0 at lean-sphincs a6d1db6.

type State = [u64; 25];
type Hash = [u8; N];
type Address = [u8; 22];

const N: usize = 18;
const RATE: usize = 136;
const KECCAK: u8 = 0x01;
const SHAKE: u8 = 0x1f;
const SHA3: u8 = 0x06;
const SEED: [u8; 32] = [9; 32];
const FRAME: &[u8] = b"\x00\x28leanSPHINCS:n18:h5.5.18:k16a10w16v36T340";
const MESSAGE: [u8; 36] = [
    0xbb, 0x0b, 0xc6, 0x57, 0xe2, 0x9b, 0x1d, 0xa9, 0x3f, 0x36, 0x17, 0x8c, 0x3d, 0x9a, 0x65, 0x88,
    0x90, 0x48, 0x04, 0xdf, 0x06, 0x2e, 0x9a, 0xb4, 0x46, 0x55, 0xcf, 0x14, 0xe2, 0x25, 0x2d, 0x0e,
    0xec, 0x4c, 0xbc, 0x7f,
];
const SIGNATURE_SHA3: [u8; 32] = [
    0x0e, 0x79, 0xea, 0x99, 0x83, 0x3c, 0x39, 0x0a, 0x87, 0x28, 0x77, 0x5d, 0xd6, 0x26, 0x8d, 0xd0,
    0x47, 0x47, 0xe6, 0xcd, 0x2a, 0x99, 0x05, 0x8e, 0xe3, 0x51, 0x26, 0x02, 0x5f, 0x90, 0x3c, 0x70,
];

const LOWER_HEIGHT: usize = 5;
const KEPT_HEIGHT: usize = 10;
const TOP_HEIGHT: usize = 18;
const FORS_TREES: usize = 16;
const FORS_HEIGHT: usize = 10;
const CHAINS: usize = 36;
const CHAIN_STEPS: usize = 15;

const CHAIN: u8 = 0;
const WOTS_PK: u8 = 1;
const TREE: u8 = 2;
const FORS_TREE: u8 = 3;
const FORS_ROOTS: u8 = 4;
const WOTS_PRF: u8 = 5;
const FORS_PRF: u8 = 6;
const ENCODING: u8 = 7;
const SURROGATE: u8 = 8;
const KEYS: u8 = 9;

fn absorb(state: &mut State, block: &[u8; RATE]) {
    for (lane, word) in state.iter_mut().zip(block.as_chunks::<8>().0) {
        *lane ^= u64::from_le_bytes(*word);
    }
}

fn padding(tail: &[u8], suffix: u8) -> [u8; RATE] {
    let mut block = [0; RATE];
    block[..tail.len()].copy_from_slice(tail);
    block[tail.len()] = suffix;
    block[RATE - 1] |= 0x80;
    block
}

fn squeeze(state: &State, bytes: &mut [u8]) {
    for (word, lane) in bytes.chunks_mut(8).zip(state) {
        word.copy_from_slice(&lane.to_le_bytes()[..word.len()]);
    }
}

// All three domains share the same rate and little-endian lane packing.
fn sponge(cpu: fn(&mut State), suffix: u8, parts: &[&[u8]], out: &mut [u8]) {
    let input = parts.concat();
    let (blocks, tail) = input.as_chunks::<RATE>();
    let mut state = [0; 25];
    for block in blocks {
        absorb(&mut state, block);
        cpu(&mut state);
    }
    absorb(&mut state, &padding(tail, suffix));
    for block in out.chunks_mut(RATE) {
        cpu(&mut state);
        squeeze(&state, block);
    }
}

#[derive(Clone, Copy)]
struct Position {
    layer: u8,
    tree: usize,
    leaf: usize,
}

impl Position {
    fn at(index: usize, layer: u8) -> Self {
        let height = [LOWER_HEIGHT, LOWER_HEIGHT, TOP_HEIGHT][usize::from(layer)];
        let shifted = index >> (usize::from(layer) * LOWER_HEIGHT);
        Self {
            layer,
            tree: shifted >> height,
            leaf: shifted & ((1 << height) - 1),
        }
    }

    fn address(self, kind: u8, word2: usize, word3: usize) -> Address {
        let mut address = [0; 22];
        address[0] = self.layer;
        address[1..9].copy_from_slice(&(self.tree as u64).to_be_bytes());
        address[9] = kind;
        address[10..14].copy_from_slice(&(self.leaf as u32).to_be_bytes());
        address[14..18].copy_from_slice(&(word2 as u32).to_be_bytes());
        address[18..22].copy_from_slice(&(word3 as u32).to_be_bytes());
        address
    }

    fn node(self, height: usize, index: usize) -> Address {
        Self { leaf: 0, ..self }.address(TREE, height, index)
    }
}

fn hash_many(states: impl Iterator<Item = State>, permute: &impl Fn(&mut [State])) -> Vec<Hash> {
    let mut states: Vec<_> = states.collect();
    permute(&mut states);
    states
        .iter()
        .map(|state| {
            let mut hash = [0; N];
            squeeze(state, &mut hash);
            hash
        })
        .collect()
}

// Each level stores the forest in tree order. Parent i hashes children 2i and 2i+1 in order.
fn merkle(
    leaves: Vec<Hash>,
    height: usize,
    label: impl Fn(usize, usize) -> Address,
    fixture: &Fixture,
    permute: &impl Fn(&mut [State]),
) -> Vec<Vec<Hash>> {
    let mut levels = vec![leaves];
    for z in 1..=height {
        let children = levels[z - 1].as_chunks::<2>().0;
        levels.push(hash_many(
            children
                .iter()
                .enumerate()
                .map(|(i, pair)| fixture.short_hash(label(z, i), pair.as_flattened())),
            permute,
        ));
    }
    levels
}

// With leaves first, level z opens the sibling of the ancestor at leaf >> z.
fn append_path(sig: &mut Vec<u8>, levels: &[Vec<Hash>], leaf: usize) {
    for (z, level) in levels[..levels.len() - 1].iter().enumerate() {
        sig.extend(level[(leaf >> z) ^ 1]);
    }
}

struct Fixture {
    cpu: fn(&mut State),
    public_seed: Hash,
}

impl Fixture {
    fn keccak<const L: usize>(&self, parts: &[&[u8]]) -> [u8; L] {
        let mut out = [0; L];
        sponge(self.cpu, KECCAK, parts, &mut out);
        out
    }

    fn th(&self, address: Address, input: &[u8]) -> Hash {
        self.keccak(&[&self.public_seed, &address, input])
    }

    // These leaf, chain and node inputs each absorb exactly one padded rate block.
    fn short_hash(&self, address: Address, input: &[u8]) -> State {
        let mut bytes = [0; RATE];
        bytes[..N].copy_from_slice(&self.public_seed);
        bytes[N..N + address.len()].copy_from_slice(&address);
        let start = N + address.len();
        bytes[start..start + input.len()].copy_from_slice(input);
        bytes[start + input.len()] = KECCAK;
        bytes[RATE - 1] |= 0x80;
        let mut state = [0; 25];
        absorb(&mut state, &bytes);
        state
    }

    fn chunks(&self, count: usize, address: Address) -> Vec<Hash> {
        // One SHAKE stream per address, split into consecutive N-byte values.
        let mut bytes = vec![[0; N]; count];
        sponge(
            self.cpu,
            SHAKE,
            &[&self.public_seed, &address, &SEED],
            bytes.as_flattened_mut(),
        );
        bytes
    }

    fn wots_starts(&self, pos: Position) -> Vec<Hash> {
        self.chunks(CHAINS, pos.address(WOTS_PRF, 0, 0))
    }

    fn chain(&self, pos: Position, chain: usize, start: Hash, stop: usize) -> Hash {
        // Position j of a chain feeds the step labelled j to reach position j + 1.
        (0..stop).fold(start, |value, j| {
            self.th(pos.address(CHAIN, chain, j), &value)
        })
    }

    fn wots_pk(&self, pos: Position) -> Hash {
        let ends: Vec<_> = self
            .wots_starts(pos)
            .into_iter()
            .enumerate()
            .map(|(i, start)| self.chain(pos, i, start, CHAIN_STEPS))
            .collect();
        self.th(pos.address(WOTS_PK, 0, 0), ends.as_flattened())
    }

    fn append_wots(&self, sig: &mut Vec<u8>, pos: Position, message: Hash) -> u32 {
        let address = pos.address(ENCODING, 0, 0);
        // The signature uses the least counter whose first 36 nibbles sum to 340.
        let (counter, digits) = (0..=u32::MAX)
            .find_map(|counter| {
                let hash = self.keccak::<N>(&[
                    &self.public_seed,
                    &address,
                    &message,
                    &counter.to_be_bytes(),
                ]);
                let digits: [u8; CHAINS] =
                    std::array::from_fn(|i| (hash[i / 2] >> (4 * (1 - i % 2))) & 15);
                (digits.iter().map(|&d| u16::from(d)).sum::<u16>() == 340)
                    .then_some((counter, digits))
            })
            .expect("WOTS counter");
        sig.extend(counter.to_be_bytes());
        for (i, (start, digit)) in self.wots_starts(pos).into_iter().zip(digits).enumerate() {
            sig.extend(self.chain(pos, i, start, usize::from(digit)));
        }
        counter
    }

    fn append_fors(
        &self,
        sig: &mut Vec<u8>,
        pos: Position,
        digest: &[u8; 24],
        batch: &impl Fn(&mut [State]),
    ) -> Hash {
        let secrets: Vec<_> = (0..FORS_TREES)
            .flat_map(|tree| {
                self.chunks(
                    1 << FORS_HEIGHT,
                    pos.address(FORS_PRF, 0, tree << FORS_HEIGHT),
                )
            })
            .collect();
        // At every height the flattened index includes the offset of the FORS tree.
        let label = |z, i| pos.address(FORS_TREE, z, i);
        let leaves = hash_many(
            secrets
                .iter()
                .enumerate()
                .map(|(i, value)| self.short_hash(label(0, i), value)),
            batch,
        );
        let levels = merkle(leaves, FORS_HEIGHT, label, self, batch);
        for tree in 0..FORS_TREES {
            let selected = (tree * FORS_HEIGHT..(tree + 1) * FORS_HEIGHT).fold(0, |index, bit| {
                (index << 1) | usize::from((digest[bit / 8] >> (7 - bit % 8)) & 1)
            });
            let leaf = (tree << FORS_HEIGHT) + selected;
            sig.extend(secrets[leaf]);
            append_path(sig, &levels, leaf);
        }
        self.th(
            pos.address(FORS_ROOTS, 0, 0),
            levels[FORS_HEIGHT].as_flattened(),
        )
    }

    fn lower_trees(
        &self,
        positions: [Position; 2],
        batch: &impl Fn(&mut [State]),
    ) -> Vec<Vec<Hash>> {
        let width = 1 << LOWER_HEIGHT;
        let leaves: Vec<_> = positions
            .into_iter()
            .flat_map(|pos| (0..width).map(move |leaf| Position { leaf, ..pos }))
            .collect();
        let mut chains: Vec<_> = leaves
            .iter()
            .flat_map(|&pos| self.wots_starts(pos))
            .collect();
        // Public keys depend only on their addresses, so both layers advance together.
        for step in 0..CHAIN_STEPS {
            chains = hash_many(
                chains.iter().enumerate().map(|(i, value)| {
                    self.short_hash(leaves[i / CHAINS].address(CHAIN, i % CHAINS, step), value)
                }),
                batch,
            );
        }
        let keys = leaves
            .into_iter()
            .zip(chains.as_chunks::<CHAINS>().0)
            .map(|(pos, ends)| self.th(pos.address(WOTS_PK, 0, 0), ends.as_flattened()))
            .collect();
        merkle(
            keys,
            LOWER_HEIGHT,
            |z, i| {
                let width = width >> z;
                positions[i / width].node(z, i % width)
            },
            self,
            batch,
        )
    }

    fn randomizer(&self, root: Hash, prf: &[u8]) -> (Hash, usize, [u8; 24]) {
        let mut r = self.keccak::<N>(&[prf, &self.public_seed, FRAME, &MESSAGE]);
        for _ in 0..=u32::MAX {
            let digest = self.keccak::<24>(&[&r, &self.public_seed, &root, FRAME, &MESSAGE]);
            let high = u32::from_be_bytes([0, digest[20] & 0x7f, digest[21], digest[22]]);
            let index = ((high as usize) << 5) | usize::from(digest[23] & 31);
            if Position::at(index, 2).leaf < 1 << KEPT_HEIGHT {
                return (r, index, digest);
            }
            // Search in big-endian order, wrapping modulo 2^(8N).
            for byte in r.iter_mut().rev() {
                *byte = byte.wrapping_add(1);
                if *byte != 0 {
                    break;
                }
            }
        }
        panic!("randomizer search exhausted");
    }
}

pub(super) fn check(cpu: fn(&mut [u64; 25]), batch: impl Fn(&mut [[u64; 25]])) {
    let mut key = [0; N + 32];
    let keys = Position::at(0, 0).address(KEYS, 0, 0);
    sponge(
        cpu,
        SHAKE,
        &[b"leanSPHINCS", &[0; 6], &[KEPT_HEIGHT as u8], &keys, &SEED],
        &mut key,
    );
    let (public_seed, prf) = key.split_at(N);
    let fixture = Fixture {
        cpu,
        public_seed: public_seed.try_into().unwrap(),
    };

    let top = Position::at(0, 2);
    let leaves = (0..1 << KEPT_HEIGHT)
        .map(|leaf| fixture.wots_pk(Position { leaf, ..top }))
        .collect();
    let kept = merkle(
        leaves,
        KEPT_HEIGHT,
        |z, i| top.node(z, i),
        &fixture,
        &|states| {
            states.iter_mut().for_each(cpu);
        },
    );
    // Above the retained left subtree, each surrogate is a right sibling.
    let surrogates = fixture.chunks(TOP_HEIGHT - KEPT_HEIGHT, top.address(SURROGATE, 0, 0));
    let root = surrogates
        .iter()
        .enumerate()
        .fold(kept[KEPT_HEIGHT][0], |root, (i, &right)| {
            fixture.th(
                top.node(KEPT_HEIGHT + i + 1, 0),
                [root, right].as_flattened(),
            )
        });
    let (r, index, digest) = fixture.randomizer(root, prf);
    let positions = std::array::from_fn::<_, 3, _>(|layer| Position::at(index, layer as u8));

    let mut sig = r.to_vec();
    let mut message = fixture.append_fors(&mut sig, positions[0], &digest, &batch);
    let lower = fixture.lower_trees([positions[0], positions[1]], &batch);
    let counters = positions.map(|pos| {
        let counter = fixture.append_wots(&mut sig, pos, message);
        let layer = usize::from(pos.layer);
        if layer < 2 {
            append_path(&mut sig, &lower, (layer << LOWER_HEIGHT) + pos.leaf);
            message = lower[LOWER_HEIGHT][layer];
        } else {
            append_path(&mut sig, &kept, pos.leaf);
            sig.extend(surrogates.as_flattened());
        }
        counter
    });
    assert_eq!(counters, [2302, 61, 4034]);
    assert_eq!(sig.len(), 5646);
    let mut digest = [0; 32];
    sponge(cpu, SHA3, &[&sig], &mut digest);
    assert_eq!(digest, SIGNATURE_SHA3);
    if let Some(path) = std::env::var_os("FE_SPHINCS_VECTOR") {
        let expected = std::fs::read(path).expect("read FE_SPHINCS_VECTOR");
        assert_eq!(sig, expected, "leanSPHINCS signature bytes");
        println!(
            "Matched all {} public signature bytes, counters {counters:?}",
            sig.len()
        );
    }
}

/// Independent byte-oriented oracle for the packed GPU entry.
pub(super) fn chain_case(
    row: usize,
    signing: bool,
    offset: usize,
    stop: usize,
) -> (Vec<u32>, Vec<u32>) {
    let fixture = Fixture {
        cpu: |s| *s = super::keccak_f1600(*s),
        public_seed: std::array::from_fn(|i| i as u8),
    };
    let index = 0x0abc_def0;
    let pos = if signing {
        Position {
            leaf: row % 32,
            ..Position::at(index, (row / 32) as u8)
        }
    } else {
        Position {
            leaf: row,
            ..Position::at(0, 2)
        }
    };
    let pack = |hash: Hash| {
        let mut bytes = [0; 20];
        bytes[..N].copy_from_slice(&hash);
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect::<Vec<_>>()
    };
    let mut input = vec![2, row as u32, offset as u32];
    input.extend(pack(fixture.public_seed));
    if signing {
        input.push((index >> LOWER_HEIGHT) as u32);
    }
    let mut expected = Vec::new();
    for (i, start) in fixture.wots_starts(pos).into_iter().take(2).enumerate() {
        input.extend(pack(fixture.chain(pos, i, start, offset)));
        expected.extend(pack(fixture.chain(pos, i, start, stop)));
    }
    (input, expected)
}

/// Public synthetic inputs for a whole scheduled rectangle. No signing material.
pub(super) fn chain_reference(signing: bool, rows: usize) -> Vec<u8> {
    chain_prefix(signing, rows, CHAIN_STEPS)
}

pub(super) fn chain_prefix(signing: bool, rows: usize, steps: usize) -> Vec<u8> {
    assert!(steps <= CHAIN_STEPS);
    let fixture = Fixture {
        cpu: |s| *s = super::keccak_f1600(*s),
        public_seed: std::array::from_fn(|i| i as u8),
    };
    let mut bytes = Vec::with_capacity(rows * CHAINS * 20);
    for row in 0..rows {
        let pos = if signing {
            Position {
                leaf: row % 32,
                ..Position::at(0x0abc_def0, (row / 32) as u8)
            }
        } else {
            Position {
                leaf: row,
                ..Position::at(0, 2)
            }
        };
        for column in 0..CHAINS {
            let lane = row * CHAINS + column;
            let start = std::array::from_fn(|i| (lane * 37 + (lane >> 8) + i * 13) as u8);
            bytes.extend(fixture.chain(pos, column, start, steps));
            bytes.extend([0, 0]);
        }
    }
    bytes
}
