# Classic Solidity fixture

The starting files are the unchanged fe.toml and src tree of classic-sol-fe at 49ea9fb3e7f562153e643c85305e209c7728b4d6. This copy isolates the compiler integration tests from changes to the upstream ingot. The original byte emitter is a baseline for the port.

The integration port keeps the parser and adds provenance for initializers and local types. It removes the source emitter, its on-chain text runner, exports and prefix assertions. The Counter parser control checks layout and selector directly. The separate classic_generation ingot consumes the parsed AST. The original source and runner remain available at the pinned revision.
