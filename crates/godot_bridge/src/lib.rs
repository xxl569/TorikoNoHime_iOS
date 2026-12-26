//! 《虜ノ姫 ～淫魔の調律～》Godot 4.3 GDExtension 桥接入口

mod engine_node;

use godot::prelude::*;

struct TorikoExtension;

#[gdextension]
unsafe impl ExtensionLibrary for TorikoExtension {}
