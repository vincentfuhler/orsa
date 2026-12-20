@group(0) @binding(0) var<uniform> ctx: Context;
@group(0) @binding(1) var<storage, read> selected: array<vec2u>;

const STYLE_NORMAL: u32 = 0;
const STYLE_RANDOM: u32 = 1;
const STYLE_RENDERED: u32 = 2;

const SELECTED_COLOR: vec3f = vec3f(0.2, 0.2, 1.0);
const OOB_COLOR: vec3f = vec3f(1.0, 0.0, 0.0);
const OVERHANG_COLOR: vec3f = vec3f(0.67, 0.65, 0.38);
// mslicer-ai: Sichtflächen in einer Kontrastfarbe zur Modellfarbe (`mark_color`), schraffiert
// mit einem zweiten Ton (`mark_alt`); Streifenbreite in Pixeln
const STRIPE_PX: f32 = 7.0;
// Tönung der Vorschau (Fläche unter dem Zeiger im Wahlmodus), dezenter als die Markierung
const PREVIEW_MIX: f32 = 0.45;
// ORSA: Risiko-Overlay – Fläche getönt, darauf ein Punktraster im dunklen Ton (Abstand und Radius
// in Pixeln); Stützen flächig. Gedimmt (`risk_dim` < 1) Richtung Modellfarbe – die gezeigte
// (pulsierende) Zone nie. Bei offener Loch-Vorschau ungedimmt (P9a): Zonen bleiben voll rot.
const RISK_MIX: f32 = 0.7;
const RISK_DOT_PX: f32 = 7.0;
const RISK_DOT_R: f32 = 1.6;
// Puls einer gezeigten Zone: zwischen ihrer Farbe und einer helleren Fassung derselben Farbe
// (Rot ↔ helleres Rot, Gelb ↔ helleres Gelb) – nicht nach Weiß, sonst ist Rot kaum zu erkennen
const PULSE_GAIN: f32 = 1.45;
const PULSE_LIFT: f32 = 0.12;
// ORSA: Wände gebohrter Löcher dezent in der Loch-Farbe (`hole_color`), Anteil
const HOLE_MIX: f32 = 0.6;
// ORSA: „Zeigen“ einer verdeckten Zone – von ihren Verdeckern (Bereiche `fade`: Modelle, Stützen,
// Streben, Raft) bleibt nur jedes SEE_THROUGH_PX-te Pixel je Richtung (stark durchscheinend), die
// pulsierende Zone voll
const SEE_THROUGH_PX: u32 = 3u;

struct Context {
    transform: mat4x4f,
    model_transform: mat4x4f,
    build_volume: vec3f,
    model_color: vec3f,
    render_style: u32,
    overhang_angle: f32,
    id: u32,
    selected: vec2u,
    visible: vec2u,
    preview: vec2u,
    mark_color: vec3f,
    mark_alt: vec3f,
    risk_yellow: vec2u,
    risk_red: vec2u,
    pulse: vec2u,
    hide: vec2u,
    pulse_level: f32,
    overhang_mix: f32,
    risk_dots: u32,
    risk_yellow_color: vec3f,
    risk_red_color: vec3f,
    fade: vec2u,
    hole_wall: vec2u,
    hole_color: vec3f,
    risk_dim: f32
}

struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(1) world_position: vec3f,
}

struct FragmentOutput {
    @location(0) color: vec4f,
    @location(1) model: vec2u,
    @location(2) normal: vec4f,
}

@vertex
fn vert(@location(0) xyz: vec3f) -> VertexOutput {
    let position = vec4(xyz, 1.0);
    return VertexOutput(
        ctx.transform * position,
        (ctx.model_transform * position).xyz,
    );
}

@fragment
fn frag(
   in: VertexOutput,
   @builtin(primitive_index) index: u32,
   @builtin(front_facing) is_front: bool
) -> FragmentOutput {
    return shade(in, index, is_front);
}

// ORSA: DX12 (FXC) übersetzt `frag` nicht – naga ordnet SV_IsFrontFace vor SV_PrimitiveID ein,
// FXC verlangt die umgekehrte Reihenfolge (error X4576). Dort zeichnet BasePass Vorder- und
// Rückseiten getrennt (Culling) mit diesen Einstiegspunkten, ohne `front_facing`.
@fragment
fn frag_front(in: VertexOutput, @builtin(primitive_index) index: u32) -> FragmentOutput {
    return shade(in, index, true);
}

@fragment
fn frag_back(in: VertexOutput, @builtin(primitive_index) index: u32) -> FragmentOutput {
    return shade(in, index, false);
}

fn shade(in: VertexOutput, index: u32, is_front: bool) -> FragmentOutput {
    // ORSA: ausgeblendete Dreiecke (Querstreben) – weder sichtbar noch wählbar
    if index >= ctx.hide.x && index < ctx.hide.y {
        discard;
    }
    if in_ranges(index, ctx.fade) && !in_ranges(index, ctx.pulse) {
        let px = vec2u(in.position.xy);
        if px.x % SEE_THROUGH_PX != 0u || px.y % SEE_THROUGH_PX != 0u {
            discard;
        }
    }
    let normal = screen_normal(in.world_position);
    return FragmentOutput(
        render(is_front, in, index, normal),
        vec2(ctx.id, index),
        vec4(normal, 0.0)
    );
}

fn render(is_front: bool, in: VertexOutput, index: u32, normal: vec3f) -> vec4f {
    switch ctx.render_style {
        case STYLE_NORMAL: {
            return vec4f(normal * 0.5 + 0.5, 1.0);
        }
        case STYLE_RANDOM: {
            seed = index;
            return vec4f(vec3f(rand(), rand(), rand()), 1.0);
        }
        case STYLE_RENDERED: {
            var color = ctx.model_color;
            if bitcast<u32>(ctx.overhang_angle) != 0xFFFFFFFF {
                color = mix(color, OVERHANG_COLOR, ctx.overhang_mix * (1.0 - smoothstep(0, ctx.overhang_angle, acos(-normal.z))));
            }

            color = mark(color, index, in.position.xy);
            if in_ranges(index, ctx.hole_wall) {
                color = mix(color, ctx.hole_color, HOLE_MIX);
            }
            color = risk(color, index, in.position.xy);
            color = select(color, SELECTED_COLOR, in_ranges(index, ctx.selected));
            color = select(vec3f(.5), color, is_front);
            color = select(color, OOB_COLOR, outside_build_volume(in.world_position));

            return vec4f(color, 1.0);
        }
        default: {
            return vec4f();
        }
    }
}

// mslicer-ai: Markierung schräg schraffiert (Kontrastfarbe / zweiter Ton), Vorschau nur getönt;
// liegt die Vorschau auf einer Markierung (Klick hebt sie auf), wechseln die Streifen mit der
// Modellfarbe.
// (Ein Rückgabepunkt: FXC warnt bei frühen `return` sonst X4000, obwohl jeder Pfad einen Wert hat.)
fn mark(color: vec3f, index: u32, pixel: vec2f) -> vec3f {
    let marked = in_ranges(index, ctx.visible);
    let hovered = in_ranges(index, ctx.preview);
    let stripe = fract((pixel.x + pixel.y) / (2.0 * STRIPE_PX)) < 0.5;
    let striped = select(select(ctx.mark_alt, color, hovered), ctx.mark_color, stripe);
    let tinted = select(color, mix(color, ctx.mark_color, PREVIEW_MIX), hovered);
    return select(tinted, striped, marked);
}

// ORSA: Risiko-Overlay (Rot vor Gelb) und Puls einer gezeigten Zone (zwischen ihrer Farbe und
// einer helleren Fassung derselben). Die gezeigte Zone steht immer in ihrer vollen Stufenfarbe,
// auch wenn das übrige Overlay gedimmt ist (sonst würde aus gedimmtem Rot beim Aufhellen Weiß).
fn risk(color: vec3f, index: u32, pixel: vec2f) -> vec3f {
    var out = color;
    let red = in_ranges(index, ctx.risk_red);
    let colored = red || in_ranges(index, ctx.risk_yellow);
    let focused = in_ranges(index, ctx.pulse);
    let full = select(ctx.risk_yellow_color, ctx.risk_red_color, red);
    let tone = select(mix(ctx.model_color, full, ctx.risk_dim), full, focused);
    if colored {
        if ctx.risk_dots != 0u {
            out = mix(color, tone, RISK_MIX);
            let cell = fract(pixel / RISK_DOT_PX) - 0.5;
            if length(cell) * RISK_DOT_PX < RISK_DOT_R {
                out = tone * 0.45;
            }
        } else {
            out = tone;
        }
    }
    if ctx.pulse_level > 0.0 && focused {
        // gefärbte Zone: flächig in ihrer Farbe (ohne Punktraster), sonst die Fläche selbst
        let base = select(out, tone, colored);
        let bright = min(base * PULSE_GAIN + vec3f(PULSE_LIFT), vec3f(1.0));
        out = mix(base, bright, ctx.pulse_level);
    }
    return out;
}

// Bereiche `span` = (start, Anzahl) in `selected`, sortiert und ohne Überlappung: binäre Suche.
fn in_ranges(face: u32, span: vec2u) -> bool {
    var lo = span.x;
    var hi = span.x + span.y;
    while (lo < hi) {
        let mid = (lo + hi) / 2u;
        let range = selected[mid];
        if (face < range.x) {
            hi = mid;
        } else if (face >= range.y) {
            lo = mid + 1u;
        } else {
            return true;
        }
    }

    return false;
}

fn outside_build_volume(pos: vec3f) -> bool {
    let build = ctx.build_volume / 2.0;
    return pos.x < -build.x || pos.x > build.x
        || pos.y < -build.y || pos.y > build.y
        || pos.z < -0.01    || pos.z > ctx.build_volume.z;
}
