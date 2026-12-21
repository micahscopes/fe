use std::fmt;
use std::str::FromStr;

pub use sonatina_triple::{EVM_PROPOSALS_TOML, EVM_PROPOSALS_TOML_SHA256, ProposalCombo};

/// Exact contents of Fe's vendored `data/evm-proposals.toml` table.
pub const VENDORED_EVM_PROPOSALS_TOML: &str = include_str!("../../data/evm-proposals.toml");

/// The Ethereum fork family whose instruction set EVM code may use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EvmVersion {
    #[default]
    Osaka,
    Amsterdam,
    Bogota,
}

impl EvmVersion {
    pub const ALL: [Self; 3] = [Self::Osaka, Self::Amsterdam, Self::Bogota];

    /// The version `name` names, as `--evm-version` and the `evmVersion`
    /// metadata field spell it.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|version| version.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Osaka => "osaka",
            Self::Amsterdam => "amsterdam",
            Self::Bogota => "bogota",
        }
    }
}

impl fmt::Display for EvmVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

pub fn evm_instruction_mnemonic(ir_name: &str) -> String {
    ir_name
        .trim_start_matches("evm_")
        .replace('_', "")
        .to_ascii_uppercase()
}

/// The resolved fork and explicit proposal combination for one compilation.
///
/// Parsing, canonicalization, aliases, dependencies, and opcode conflicts are
/// delegated to `sonatina_triple::ProposalCombo`, backed by the shared
/// `evm-proposals.toml` table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EvmTarget {
    combo: ProposalCombo,
}

impl Default for EvmTarget {
    fn default() -> Self {
        Self::new(EvmVersion::default())
    }
}

impl EvmTarget {
    pub fn new(version: EvmVersion) -> Self {
        let combo = match version {
            EvmVersion::Osaka => ProposalCombo::OSAKA,
            EvmVersion::Amsterdam => ProposalCombo::AMSTERDAM,
            EvmVersion::Bogota => ProposalCombo::DEVNET0,
        };
        Self { combo }
    }

    pub fn from_combo(combo: ProposalCombo) -> Self {
        Self { combo }
    }

    pub const fn proposals_sha256() -> &'static str {
        ProposalCombo::table_sha256()
    }

    pub fn combo(self) -> ProposalCombo {
        self.combo
    }

    pub fn canonical(self) -> &'static str {
        self.combo.canonical()
    }

    pub fn version(self) -> EvmVersion {
        if self.combo == ProposalCombo::OSAKA {
            EvmVersion::Osaka
        } else if self.combo == ProposalCombo::AMSTERDAM {
            EvmVersion::Amsterdam
        } else {
            EvmVersion::Bogota
        }
    }

    pub fn has_variable_claims(self) -> bool {
        self.combo.has_variable_claims()
    }

    pub fn has_vouch(self) -> bool {
        self.combo.has_vouch()
    }

    pub fn has_txparam_sig_hash(self) -> bool {
        self.combo.has_txparam_sig_hash()
    }

    /// Diagnoses disabled instructions and suggests a valid target for them.
    pub fn instruction_error(self, instruction: &str) -> Option<String> {
        match instruction {
            "evm_has_claim_mem" => (!self.combo.has_variable_claims()).then(|| {
                "Memory-based HASCLAIM requires variable claims (EIP-8141@70b153fe or EIPs PR #12930); use --evm-version bogota@70b153fe or bogota+12930"
                    .into()
            }),
            "evm_has_claim" => {
                if self.combo.has_variable_claims() {
                    Some("Word-based HASCLAIM requires the legacy claim format; use FrameTx::has_claim_encoded for variable claims".into())
                } else if !self.combo.allows_frame_ops() {
                    Some("HASCLAIM requires EIP-8141; use --evm-version bogota".into())
                } else {
                    None
                }
            }
            "evm_vouch" => (!self.combo.has_vouch()).then(|| {
                "VOUCH requires EIP-8565; use --evm-version bogota@70b153fe".into()
            }),
            "evm_tx_param"
            | "evm_frame_data_load"
            | "evm_frame_data_copy"
            | "evm_frame_param"
            | "evm_approve" => (!self.combo.allows_frame_ops()).then(|| {
                let mnemonic = evm_instruction_mnemonic(instruction);
                format!("{mnemonic} requires EIP-8141; use --evm-version bogota")
            }),
            "evm_set_self_delegate" => (!self.combo.allows_set_self_delegate()).then(|| {
                "SETSELFDELEGATE requires EIP-7851; use --evm-version bogota".into()
            }),
            "evm_set_code_from" => (!self.combo.allows_set_code_from()).then(|| {
                "SETCODEFROM requires EIP-8298; use --evm-version bogota-7851+8298".into()
            }),
            "evm_tx_trace" => (!self.combo.allows_tx_trace()).then(|| {
                "TXTRACE requires EIP-7906; use --evm-version bogota+7906".into()
            }),
            "evm_event_data_copy" => (!self.combo.allows_event_data_copy()).then(|| {
                "EVENTDATACOPY requires EIP-7906; use --evm-version bogota+7906".into()
            }),
            _ => None,
        }
    }

    pub fn sonatina_target(self) -> Result<sonatina_triple::TargetTriple, String> {
        sonatina_triple::TargetTriple::parse(&format!("evm-ethereum-{}", self.combo.canonical()))
            .map_err(|error| error.to_string())
    }
}

impl FromStr for EvmTarget {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let combo = ProposalCombo::parse(value).map_err(|error| error.to_string())?;
        Ok(Self { combo })
    }
}

impl fmt::Display for EvmTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.combo.canonical())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VENDORED_VECTORS_TOML: &str = include_str!("../../data/evm-proposals-vectors.toml");

    fn sha256_hex(data: &[u8]) -> String {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let bit_len = (data.len() as u64) * 8;
        let mut msg = data.to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());
        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 64];
            for (i, word) in chunk.chunks_exact(4).enumerate() {
                w[i] = u32::from_be_bytes(word.try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let temp1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let temp2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(temp1);
                d = c;
                c = b;
                b = a;
                a = temp1.wrapping_add(temp2);
            }
            for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *dst = dst.wrapping_add(add);
            }
        }
        let mut out = String::with_capacity(64);
        for word in h {
            for byte in word.to_be_bytes() {
                out.push_str(&format!("{byte:02x}"));
            }
        }
        out
    }

    #[test]
    fn vendored_proposals_table_matches_pin_and_sonatina() {
        const PINNED_SHA256: &str =
            "07181530b12b275e7620e695d70dbdfb693dd0620186c38cdd00fd17f9111279";
        assert_eq!(VENDORED_EVM_PROPOSALS_TOML, EVM_PROPOSALS_TOML);
        assert_eq!(EVM_PROPOSALS_TOML_SHA256, PINNED_SHA256);
        assert_eq!(EvmTarget::proposals_sha256(), PINNED_SHA256);
        assert_eq!(
            sha256_hex(VENDORED_EVM_PROPOSALS_TOML.as_bytes()),
            PINNED_SHA256
        );
    }

    #[test]
    fn conformance_vectors_match_evm_target() {
        let doc: toml::Value = toml::from_str(VENDORED_VECTORS_TOML).expect("valid vectors TOML");
        let vectors = doc["vectors"].as_array().expect("vectors array");
        assert_eq!(vectors.len(), 53, "expected all 53 conformance vectors");

        for vector in vectors {
            let input = vector["input"].as_str().expect("input");
            let expect = vector["expect"].as_str().expect("expect");
            match expect {
                "accept" => {
                    let canonical = vector["canonical"].as_str().expect("canonical");
                    let legacy = vector["legacy"].as_bool().expect("legacy");
                    let enabled_ids: Vec<u16> = vector["enabled_ids"]
                        .as_array()
                        .expect("enabled_ids")
                        .iter()
                        .map(|v| v.as_integer().expect("integer") as u16)
                        .collect();
                    let runnable_runtime = vector["runnable_runtime"]
                        .as_bool()
                        .expect("runnable_runtime");

                    let target: EvmTarget = input
                        .parse()
                        .unwrap_or_else(|err| panic!("expected `{input}` accepted, got: {err}"));
                    assert_eq!(target.to_string(), canonical, "canonical for `{input}`");
                    assert_eq!(target.combo().is_legacy(), legacy, "legacy for `{input}`");
                    assert_eq!(
                        target.combo().enabled_ids(),
                        enabled_ids.as_slice(),
                        "enabled_ids for `{input}`"
                    );
                    assert_eq!(
                        target.combo().runnable_runtime(),
                        runnable_runtime,
                        "runnable_runtime for `{input}`"
                    );
                    let triple = target
                        .sonatina_target()
                        .unwrap_or_else(|err| panic!("sonatina_target for `{input}`: {err}"));
                    assert_eq!(
                        triple.to_string(),
                        format!("evm-ethereum-{canonical}"),
                        "sonatina triple for `{input}`"
                    );
                }
                "reject" => {
                    let reason = vector["reason"].as_str().expect("reason");
                    let err = input
                        .parse::<EvmTarget>()
                        .expect_err(&format!("expected `{input}` rejected ({reason})"));
                    assert!(
                        err.starts_with(reason),
                        "expected reason `{reason}` for `{input}`, got `{err}`"
                    );
                }
                other => panic!("unexpected vector expectation `{other}` for `{input}`"),
            }
        }
    }

    #[test]
    fn master_and_legacy_feature_flags_match_expectations() {
        let devnet: EvmTarget = "bogota".parse().unwrap();
        assert_eq!(devnet.to_string(), "bogota");
        assert!(!devnet.has_variable_claims());
        assert!(!devnet.has_vouch());
        assert!(devnet.has_txparam_sig_hash());

        let alias_devnet: EvmTarget = "bogota+8141".parse().unwrap();
        assert_eq!(alias_devnet, devnet);
        assert_eq!(alias_devnet.to_string(), "bogota");

        let master: EvmTarget = "bogota@latest".parse().unwrap();
        assert_eq!(master.to_string(), "bogota@70b153fe");
        assert!(master.has_variable_claims());
        assert!(master.has_vouch());
        assert!(!master.has_txparam_sig_hash());
        assert!(master.instruction_error("evm_vouch").is_none());
        assert!(master.instruction_error("evm_has_claim_mem").is_none());
        assert!(master.instruction_error("evm_has_claim").is_some());
        assert!(devnet.instruction_error("evm_vouch").is_some());

        let ssz: EvmTarget = "bogota@c3fefb29".parse().unwrap();
        assert!(ssz.has_variable_claims());
        assert!(!ssz.has_vouch());
        assert!(!ssz.has_txparam_sig_hash());

        let osaka: EvmTarget = "osaka".parse().unwrap();
        assert_eq!(
            osaka.instruction_error("evm_has_claim").as_deref(),
            Some("HASCLAIM requires EIP-8141; use --evm-version bogota")
        );
        assert!(osaka.instruction_error("evm_has_claim_mem").is_some());
        assert!(osaka.instruction_error("evm_vouch").is_some());
    }
}
