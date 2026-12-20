use std::{collections::HashMap, fs, path::PathBuf};

use serde::Deserialize;

use proc_macro2::TokenStream;
use quote::{ToTokens, quote};

pub fn handle(file: PathBuf) -> anyhow::Result<TokenStream> {
    let data = fs::read(file)?;
    let parsed = toml::from_slice::<PrinterPresets>(&data)?;
    // ORSA: nur bekannte Dateiformate (Schlüssel wie in `mslicer::core::config::printers::format_from_key`)
    for (brand, presets) in &parsed.brands {
        for preset in presets {
            if let Some(format) = &preset.format
                && !FORMATS.contains(&format.as_str())
            {
                anyhow::bail!("{brand} {}: unknown format {format:?} (allowed: {FORMATS:?})", preset.name);
            }
        }
    }
    let mut entries = parsed.brands.into_iter().collect::<Vec<_>>();
    entries.sort_by(|(a, _), (b, _)| a.cmp(b));

    let keys = entries.iter().map(|(key, _)| key.as_str());
    let values = entries.iter().map(|(_, presets)| presets);

    Ok(quote! {
        &[(&str, &[PrinterPreset])] = &[
            #((#keys, &[
                #(#values),*
            ])),*
        ]
    })
}

/// ORSA: erlaubte Werte für `format` in printers.toml.
const FORMATS: &[&str] = &["goo", "ctb", "ctb-legacy", "nanodlp"];

#[derive(Debug, Deserialize)]
pub struct PrinterPresets {
    #[serde(flatten)]
    pub brands: HashMap<String, Vec<PrinterPreset>>,
}

#[derive(Debug, Deserialize)]
pub struct PrinterPreset {
    pub name: String,
    pub resolution: [u32; 2],
    pub volume: [f32; 3],
    #[serde(default)]
    pub validated: bool,
    /// ORSA: Ausgabeformat des Druckers (nur, wo sicher bekannt)
    #[serde(default)]
    pub format: Option<String>,
    /// ORSA: `per_layer_settings` im .goo-Kopf; ohne Eintrag `true` (mslicer-Standard)
    #[serde(default)]
    pub goo_per_layer: Option<bool>,
}

impl ToTokens for PrinterPreset {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let PrinterPreset {
            name,
            resolution: [res_x, res_y],
            volume: [vol_x, vol_y, vol_z],
            validated,
            format,
            goo_per_layer,
        } = self;
        let goo_per_layer = goo_per_layer.unwrap_or(true);
        let format = match format {
            Some(f) => quote! { Some(#f) },
            None => quote! { None },
        };

        tokens.extend(quote! {
            PrinterPreset {
                name: #name,
                resolution: [#res_x, #res_y],
                volume: [#vol_x, #vol_y, #vol_z],
                validated: #validated,
                format: #format,
                goo_per_layer: #goo_per_layer
            }
        });
    }
}
