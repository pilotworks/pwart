use std::collections::HashMap;

use naga::{
    back::msl,
    proc::{BoundsCheckPolicies, BoundsCheckPolicy},
    valid::{Capabilities, ValidationFlags, Validator},
};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_foundation::NSString;
use objc2_metal::{MTLCompileOptions, MTLDevice, MTLFunction, MTLLanguageVersion, MTLLibrary as _};
use pwart_hal::ShaderSource;

use crate::{ARRAY_SIZES_SLOT, slot};

/// macOS 11 and iOS 14.
const VERSION: ((u8, u8), MTLLanguageVersion) = ((2, 3), MTLLanguageVersion::Version2_3);

/// A shader file, translated and compiled.
pub struct MetalShader {
    library: Retained<ProtocolObject<dyn objc2_metal::MTLLibrary>>,
    entries: HashMap<String, Entry>,
}

/// An entry point.
struct Entry {
    /// Some names mean something else in Metal and have to change.
    name: String,
    /// Only for compute shaders. Metal wants to know it at every call.
    workgroup_size: [u32; 3],
}

impl MetalShader {
    /// Panics if the shader is wrong. All of them are part of pwart, so that is a bug.
    pub(crate) fn new(device: &ProtocolObject<dyn MTLDevice>, source: &ShaderSource<'_>) -> Self {
        let (code, entries) = translate(source.wgsl)
            .unwrap_or_else(|e| panic!("cannot translate the shader {}: {e}", source.label));
        let options = MTLCompileOptions::new();
        options.setLanguageVersion(VERSION.1);
        let library = device
            .newLibraryWithSource_options_error(&NSString::from_str(&code), Some(&options))
            .unwrap_or_else(|e| panic!("Metal rejects the shader {}: {e}", source.label));
        Self { library, entries }
    }

    pub(crate) fn function(&self, entry: &str) -> Retained<ProtocolObject<dyn MTLFunction>> {
        let name = NSString::from_str(&self.entry(entry).name);
        self.library
            .newFunctionWithName(&name)
            .unwrap_or_else(|| panic!("the shader lost its entry point {entry}"))
    }

    pub(crate) fn workgroup_size(&self, entry: &str) -> [u32; 3] {
        self.entry(entry).workgroup_size
    }

    fn entry(&self, entry: &str) -> &Entry {
        self.entries
            .get(entry)
            .unwrap_or_else(|| panic!("the shader has no entry point {entry}"))
    }
}

/// Turns WGSL into the shading language of Metal. Also returns all entry points by their
/// old names.
fn translate(wgsl: &str) -> Result<(String, HashMap<String, Entry>), String> {
    let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| e.emit_to_string(wgsl))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| e.emit_to_string(wgsl))?;

    // The same slots in every entry point.
    let mut resources = msl::EntryPointResources {
        sizes_buffer: Some(ARRAY_SIZES_SLOT as u8),
        ..Default::default()
    };
    for (_, variable) in module.global_variables.iter() {
        let Some(binding) = variable.binding else {
            continue;
        };
        let slot = Some(slot(binding.group as usize, binding.binding as usize) as u8);
        let target = match variable.space {
            naga::AddressSpace::Handle => msl::BindTarget {
                texture: slot,
                ..Default::default()
            },
            space => msl::BindTarget {
                buffer: slot,
                mutable: matches!(space, naga::AddressSpace::Storage { access }
                    if access.contains(naga::StorageAccess::STORE)),
                ..Default::default()
            },
        };
        resources.resources.insert(binding, target);
    }
    let entries = module.entry_points.iter();
    let options = msl::Options {
        lang_version: VERSION.0,
        per_entry_point_map: entries
            .clone()
            .map(|entry| (entry.name.clone(), resources.clone()))
            .collect(),
        fake_missing_bindings: false,
        // The renderer computes all indices itself, and arrays in buffers would need
        // their length passed in. Texture coordinates can depend on rounding.
        bounds_check_policies: BoundsCheckPolicies {
            index: BoundsCheckPolicy::Restrict,
            buffer: BoundsCheckPolicy::Unchecked,
            image_load: BoundsCheckPolicy::ReadZeroSkipWrite,
            binding_array: BoundsCheckPolicy::Unchecked,
        },
        // Protects against shaders from strangers.
        force_loop_bounding: false,
        ..Default::default()
    };
    let pipeline_options = msl::PipelineOptions::default();
    let (code, translation) = msl::write_string(&module, &info, &options, &pipeline_options)
        .map_err(|e| e.to_string())?;
    let mut names = HashMap::new();
    for (entry, name) in entries.zip(translation.entry_point_names) {
        let new = Entry {
            name: name.map_err(|e| e.to_string())?,
            workgroup_size: entry.workgroup_size,
        };
        names.insert(entry.name.clone(), new);
    }
    Ok((code, names))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_go_to_the_slots_of_their_group() {
        let (code, names) = translate(
            "@group(0) @binding(2) var<storage, read> table: array<vec4<f32>>;
             @group(1) @binding(0) var image: texture_2d<f32>;
             @fragment
             fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
                 return table[1] + textureLoad(image, vec2<i32>(p.xy), 0);
             }",
        )
        .unwrap();
        assert!(code.contains("[[buffer(2)]]"), "{code}");
        assert!(code.contains("[[texture(10)]]"), "{code}");
        assert!(code.contains(&names["fs_main"].name));
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(translate("fn broken( {").is_err());
    }
}
