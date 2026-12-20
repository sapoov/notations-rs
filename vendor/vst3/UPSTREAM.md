# VST3 bindings

The Rust sources and licenses come from [coupler-rs/vst3-rs at b2a45f2](https://github.com/coupler-rs/vst3-rs/tree/b2a45f2d40e602eff5a224b41613735388868590). This copy includes the VST3 bindings and their COM runtime. The manifest omits upstream example and workspace entries. The COM runtime also drops an unused import. Vendoring allows the app to build without access to the Cargo registry.
