### Added

- `weavon-wasm-filter` adds `run_plugin_with_context` and `run_plugin_to_writer_with_context`. They stop a `weavon-plugin-1` plugin with the new `PluginError::Interrupted` when the cancel token or the deadline of the `Context` stops the conversion. They check the token and the deadline before and during the run, also inside `read_at` and `write`.
- `weavon-wasm-filter` adds `PluginLimits::restricted`, with lower module, fuel, memory, read, and output limits, and `PluginLimits::for_context`. `for_context` gives the restricted limits when the host is in sandbox mode or the limits of the context are restricted.
- `weavon-core` adds `pack::PluginDescriptor`, a bounded parser for the `plugin.json` file of a pack of kind `wasm`. The file names the formats of the plugin, their file extensions, and the module of each format. `PluginDescriptor::validate_against` checks that the pack is of kind `wasm` and has each module.
- `weavon-core` adds `Context::is_sandboxed` and `Limits::is_restricted`.
