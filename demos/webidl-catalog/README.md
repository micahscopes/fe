# Webref inventory in Fe

The native command reads the selected files together, indexes definition
headers and member byte ranges and finds primary declarations for partials,
inheritance and includes. The independent checker compares the ledger with
WebIDL2, allowing leading trivia before a syntax node. It checks the source
slice, order, kind, partial flag, name, target, member count and origin.

This restores the inventory checkpoint from the 2026-11-21 session
01a1fe37-9db1-7f73-80a0-d4d329032994, lines 10395 and 42491–42542.
The identifier helper is inlined and mutable locals use current Fe syntax.
This stage treats member bodies as spans. It does not validate arbitrary
Web IDL, resolve every type or generate an adapter. A matching corpus
ledger alone cannot establish callable coverage. In particular the simple
primary lookup uses a linear scan and assumes unique primary names.

From this directory with FE an absolute compiler path and OUT an empty
scratch directory, run the following in Bash with Node and GNU tar.

```sh
set -eu
src=$PWD
"$FE" build --standalone catalog.fe --backend native -O 2 --out-dir "$OUT"
cd "$OUT"
pin=120e44bcf5c8182b7ea0e0fc1df6aec5d00d5724
curl -fsSL "https://codeload.github.com/w3c/webref/tar.gz/$pin" -o pin.tar.gz
curl -fsSL https://registry.npmjs.org/webidl2/-/webidl2-24.5.0.tgz -o parser.tgz
sha256sum -c <<'HASHES'
1f4da00b2bdcedcac0e4a0307e09689940ab15ea108c814be5601db5695b9145  pin.tar.gz
4d55f20a3bdd9724b5040ac2eff10c1120ccb96a3eabda8cfe58e3abe08d9648  parser.tgz
HASHES
tar -xzf pin.tar.gz --strip-components=2 --wildcards '*/ed/idl/*.idl'
tar -xzf parser.tgz package/dist/webidl2.js
export LC_ALL=C
./catalog idl/*.idl > corpus.tsv
node "$src/verify.mjs" idl corpus.tsv "$PWD/package/dist/webidl2.js"
echo 'd2ebc9c9c8d8c240f588bdccff76a075e4383c26208ec20e3e101502f4c7af05  corpus.tsv' | sha256sum -c
```

Replay on synthesis 3 matched 352 files, 3,736 declaration fragments,
11,777 members and 1,836 header links, including 405 cross-file partials.
The ledger had zero unresolved header references.
