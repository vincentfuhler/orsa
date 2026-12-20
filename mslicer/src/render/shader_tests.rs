//! ORSA: Prüfungen der WGSL-Shader, auch für DX12. Dort übersetzt wgpu sie über naga nach HLSL
//! und kompiliert mit FXC; FXC lehnt einige Muster ab, die Metal und Vulkan annehmen. Auf dem Mac
//! gibt es kein FXC – daher Regeln auf naga-IR, jede aus einem echten FXC-Fehler (Windows-VM).
//! Nicht abgedeckt: FXC X3511 (`textureSample` in einer Schleife nach abweichendem Kontrollfluss,
//! SSAO) – zu ungenau als Regel; dort steht `textureSampleLevel`.

use wgpu::naga::{
    self, AddressSpace, Binding, Block, BuiltIn, Function, Module, ShaderStage, Statement,
    TypeInner,
};

/// Shader-Sätze wie in den `include_shader!`-Aufrufen (Dateien werden aneinandergehängt).
const SHADERS: &[&[&str]] = &[
    &["interface/basis.wgsl", "common.wgsl"],
    &["workspace/support.wgsl", "common.wgsl"],
    &["workspace/point.wgsl"],
    &["workspace/line.wgsl"],
    &["workspace/model/base.wgsl", "common.wgsl"],
    &[
        "workspace/model/lighting.wgsl",
        "workspace/model/post.wgsl",
        "common.wgsl",
    ],
    &[
        "workspace/model/fxaa.wgsl",
        "workspace/model/post.wgsl",
        "common.wgsl",
    ],
    &[
        "workspace/model/blur.wgsl",
        "workspace/model/post.wgsl",
        "common.wgsl",
    ],
    &[
        "workspace/model/ssao.wgsl",
        "workspace/model/post.wgsl",
        "common.wgsl",
    ],
    &[
        "workspace/model/composite.wgsl",
        "workspace/model/post.wgsl",
        "common.wgsl",
    ],
    &["slice_preview/render.wgsl", "common.wgsl"],
    &["slice_preview/decompress.wgsl"],
];

/// Fragment-Einstiegspunkte, die nur außerhalb von DX12 laufen (siehe `BasePass::create`).
const NOT_ON_DX12: &[(&str, &str)] = &[("workspace/model/base.wgsl", "frag")];

fn load(files: &[&str]) -> Module {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/");
    let src: String = (files.iter())
        .map(|f| std::fs::read_to_string(format!("{dir}{f}")).unwrap())
        .collect();
    let module = naga::front::wgsl::parse_str(&src)
        .unwrap_or_else(|e| panic!("{files:?}: {}", e.emit_to_string(&src)));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{files:?}: {e:?}"));
    module
}

/// Alle Eingangs-Builtins eines Einstiegspunkts (auch in Strukturen).
fn input_builtins(module: &Module, function: &Function) -> Vec<BuiltIn> {
    let mut out = Vec::new();
    for arg in &function.arguments {
        match (&arg.binding, &module.types[arg.ty].inner) {
            (Some(Binding::BuiltIn(b)), _) => out.push(*b),
            (None, TypeInner::Struct { members, .. }) => {
                (members.iter())
                    .filter_map(|m| match m.binding {
                        Some(Binding::BuiltIn(b)) => Some(b),
                        _ => None,
                    })
                    .for_each(|b| out.push(b));
            }
            _ => {}
        }
    }
    out
}

/// Ruft `f` für jede Anweisung im Block auf (rekursiv) – mit „in einer Schleife“.
fn walk(block: &Block, in_loop: bool, f: &mut impl FnMut(&Statement, bool)) {
    for statement in block.iter() {
        f(statement, in_loop);
        match statement {
            Statement::Block(b) => walk(b, in_loop, f),
            Statement::If { accept, reject, .. } => {
                walk(accept, in_loop, f);
                walk(reject, in_loop, f);
            }
            Statement::Switch { cases, .. } => {
                cases.iter().for_each(|c| walk(&c.body, in_loop, f));
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                walk(body, true, f);
                walk(continuing, true, f);
            }
            _ => {}
        }
    }
}

#[test]
fn shaders_valid_and_fxc_compatible() {
    let mut problems = Vec::new();
    for files in SHADERS {
        let module = load(files);
        let name = files[0];

        // naga kann skalare Push-Konstanten nicht nach HLSL übersetzen (gfx-rs/wgpu#5683)
        for (_, var) in module.global_variables.iter() {
            let scalar = !matches!(module.types[var.ty].inner, TypeInner::Struct { .. });
            if var.space == AddressSpace::PushConstant && scalar {
                problems.push(format!(
                    "{name}: push constant {:?} must be a struct",
                    var.name
                ));
            }
        }

        // FXC X4576: naga legt SV_IsFrontFace vor SV_PrimitiveID, FXC verlangt es umgekehrt
        for ep in &module.entry_points {
            let builtins = input_builtins(&module, &ep.function);
            if ep.stage == ShaderStage::Fragment
                && !NOT_ON_DX12.contains(&(name, ep.name.as_str()))
                && builtins.contains(&BuiltIn::FrontFacing)
                && builtins.contains(&BuiltIn::PrimitiveIndex)
            {
                problems.push(format!(
                    "{name}: {} uses front_facing and primitive_index together (FXC X4576)",
                    ep.name
                ));
            }
        }

        // FXC X3507: Hilfsfunktion mit `discard` und Rückgabewert, in einer Schleife aufgerufen
        // (Schichtvorschau); außerhalb von Schleifen nimmt FXC sie an (Modell-Shader)
        let discarding: Vec<_> = (module.functions.iter())
            .filter(|(_, f)| {
                let mut kills = false;
                walk(&f.body, false, &mut |s, _| {
                    kills |= matches!(s, Statement::Kill)
                });
                kills && f.result.is_some()
            })
            .map(|(handle, _)| handle)
            .collect();
        let functions = (module.functions.iter().map(|(_, f)| f))
            .chain(module.entry_points.iter().map(|ep| &ep.function));
        for function in functions {
            walk(&function.body, false, &mut |statement, in_loop| {
                if let (
                    Statement::Call {
                        function: called, ..
                    },
                    true,
                ) = (statement, in_loop)
                    && discarding.contains(called)
                {
                    problems.push(format!(
                        "{name}: {:?} calls {:?} in a loop, which discards and returns a value \
                         (FXC X3507); discard in the caller",
                        function.name, module.functions[*called].name
                    ));
                }
            });
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Unter DX12 zeichnet `BasePass` Vorder- und Rückseiten mit diesen Einstiegspunkten.
#[test]
fn base_shader_has_one_sided_entry_points() {
    let module = load(&["workspace/model/base.wgsl", "common.wgsl"]);
    for name in ["frag", "frag_front", "frag_back"] {
        let ep = (module.entry_points.iter())
            .find(|ep| ep.name == name && ep.stage == ShaderStage::Fragment)
            .unwrap_or_else(|| panic!("entry point {name}"));
        let builtins = input_builtins(&module, &ep.function);
        assert!(builtins.contains(&BuiltIn::PrimitiveIndex), "{name}");
        assert_eq!(
            builtins.contains(&BuiltIn::FrontFacing),
            name == "frag",
            "{name}"
        );
    }
}
