//! TV_UICAPA: la mezcla de la variante que dibuja la interfaz en su capa.
//!
//! Sin dependencias de Windows (se prueba en cualquier máquina). Valores
//! crudos de `D3D12_BLEND` / `D3D12_BLEND_OP`.
//!
//! Cada dibujo de la interfaz hace en el destino, canal a canal,
//! `D' = Fs·src + k·D` (operación ADD). Si `Fs` no depende del destino y
//! `k` es un escalar igual para los tres canales (`INV_SRC_ALPHA`: `1-a`,
//! `ONE`: 1), la cadena de dibujos es una función afín `D_n = X + T·D_0`.
//! La capa empieza en (0,0,0,0) y guarda `X` en el color (misma mezcla de
//! color que el juego) y `1-T` en el alfa: `A' = (1-k) + k·A`, que es
//! `SrcBlendAlpha=ONE, DestBlendAlpha=INV_SRC_ALPHA` con `k = 1-a` y
//! `SrcBlendAlpha=ZERO, DestBlendAlpha=ONE` con `k = 1`. Luego
//! `escena·(1-A) + capa.rgb` (premultiplicado "over") da lo mismo que el juego.

pub const ZERO: i32 = 1;
pub const ONE: i32 = 2;
pub const SRC_COLOR: i32 = 3;
pub const INV_SRC_COLOR: i32 = 4;
pub const SRC_ALPHA: i32 = 5;
pub const INV_SRC_ALPHA: i32 = 6;
pub const DEST_ALPHA: i32 = 7;
pub const INV_DEST_ALPHA: i32 = 8;
pub const DEST_COLOR: i32 = 9;
pub const INV_DEST_COLOR: i32 = 10;
pub const SRC_ALPHA_SAT: i32 = 11;
pub const BLEND_FACTOR: i32 = 14;
pub const INV_BLEND_FACTOR: i32 = 15;
pub const SRC1_COLOR: i32 = 16;
pub const INV_SRC1_COLOR: i32 = 17;
pub const SRC1_ALPHA: i32 = 18;
pub const INV_SRC1_ALPHA: i32 = 19;
pub const ALPHA_FACTOR: i32 = 20;
pub const INV_ALPHA_FACTOR: i32 = 21;
pub const OP_ADD: i32 = 1;

/// La mezcla del destino 0 de un pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mezcla {
    pub enable: bool,
    pub logic: bool,
    pub a2c: bool,
    pub src: i32,
    pub dst: i32,
    pub op: i32,
    pub src_a: i32,
    pub dst_a: i32,
    pub op_a: i32,
    /// `RenderTargetWriteMask` (bits R,G,B,A).
    pub mask: u8,
}

/// Por qué un dibujo de interfaz no puede ir a la capa (va al destino del juego como siempre).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Fallo {
    /// Alpha-to-coverage.
    A2c = 0,
    /// Operación lógica.
    Logica = 1,
    /// Escribe solo algunos canales de color.
    Mascara = 2,
    /// Sin mezcla o destino ZERO: tapa lo de debajo (no representable sin leer la escena).
    Opaco = 3,
    /// Operación distinta de ADD.
    Op = 4,
    /// El factor de origen lee el destino.
    Origen = 5,
    /// El factor de destino no es `INV_SRC_ALPHA` ni `ONE`.
    Destino = 6,
    /// Destino sRGB (la mezcla es lineal; la capa no la reproduce).
    Srgb = 7,
    /// Varios destinos de color.
    Varios = 8,
    /// El host no hizo la variante.
    Creacion = 9,
    /// El pipeline enlazado no es el principal (variante de máscara de quads).
    Variante = 10,
    /// La vista de profundidad/estarcido del juego no se pudo rehacer.
    Profundidad = 11,
    /// Pipeline con multimuestreo (la capa es de una muestra).
    Muestras = 12,
}

pub const FALLOS: usize = 13;

impl Fallo {
    pub fn nombre(self) -> &'static str {
        [
            "a2c",
            "logica",
            "mascara",
            "opaco",
            "op",
            "origen",
            "destino",
            "srgb",
            "varios",
            "creacion",
            "variante",
            "profundidad",
            "muestras",
        ][self as usize]
    }

    pub fn de(i: usize) -> Fallo {
        const TODOS: [Fallo; FALLOS] = [
            Fallo::A2c,
            Fallo::Logica,
            Fallo::Mascara,
            Fallo::Opaco,
            Fallo::Op,
            Fallo::Origen,
            Fallo::Destino,
            Fallo::Srgb,
            Fallo::Varios,
            Fallo::Creacion,
            Fallo::Variante,
            Fallo::Profundidad,
            Fallo::Muestras,
        ];
        TODOS[i]
    }
}

fn origen_valido(f: i32) -> bool {
    matches!(
        f,
        ZERO | ONE
            | SRC_COLOR
            | INV_SRC_COLOR
            | SRC_ALPHA
            | INV_SRC_ALPHA
            | BLEND_FACTOR
            | INV_BLEND_FACTOR
            | SRC1_COLOR
            | INV_SRC1_COLOR
            | SRC1_ALPHA
            | INV_SRC1_ALPHA
            | ALPHA_FACTOR
            | INV_ALPHA_FACTOR
    )
}

/// La mezcla de la variante que dibuja en la capa, o por qué no se puede.
pub fn variante(m: &Mezcla) -> Result<Mezcla, Fallo> {
    if m.a2c {
        return Err(Fallo::A2c);
    }
    if m.logic {
        return Err(Fallo::Logica);
    }
    let color = m.mask & 7;
    if color == 0 {
        // Solo estarcido/profundidad (las máscaras de Scaleform): nada que escribir en la capa.
        return Ok(Mezcla { mask: 0, ..*m });
    }
    if color != 7 {
        return Err(Fallo::Mascara);
    }
    if !m.enable {
        return Err(Fallo::Opaco);
    }
    if m.op != OP_ADD {
        return Err(Fallo::Op);
    }
    if !origen_valido(m.src) {
        return Err(Fallo::Origen);
    }
    let (src_a, dst_a) = match m.dst {
        INV_SRC_ALPHA => (ONE, INV_SRC_ALPHA),
        ONE => (ZERO, ONE),
        ZERO => return Err(Fallo::Opaco),
        _ => return Err(Fallo::Destino),
    };
    Ok(Mezcla {
        enable: true,
        logic: false,
        a2c: false,
        src: m.src,
        dst: m.dst,
        op: OP_ADD,
        src_a,
        dst_a,
        op_a: OP_ADD,
        mask: 0xF,
    })
}

/// El factor `f` (canal `c`: 0..3 color, 3 alfa) como lo aplica D3D12.
pub fn factor(f: i32, c: usize, src: [f32; 4], src1: [f32; 4], dst: [f32; 4], k: [f32; 4]) -> f32 {
    let alpha = c == 3;
    match f {
        ZERO => 0.0,
        ONE => 1.0,
        SRC_COLOR => src[c],
        INV_SRC_COLOR => 1.0 - src[c],
        SRC_ALPHA => src[3],
        INV_SRC_ALPHA => 1.0 - src[3],
        DEST_ALPHA => dst[3],
        INV_DEST_ALPHA => 1.0 - dst[3],
        DEST_COLOR => dst[c],
        INV_DEST_COLOR => 1.0 - dst[c],
        SRC_ALPHA_SAT => {
            if alpha {
                1.0
            } else {
                src[3].min(1.0 - dst[3])
            }
        }
        BLEND_FACTOR => k[c],
        INV_BLEND_FACTOR => 1.0 - k[c],
        SRC1_COLOR => src1[c],
        INV_SRC1_COLOR => 1.0 - src1[c],
        SRC1_ALPHA => src1[3],
        INV_SRC1_ALPHA => 1.0 - src1[3],
        ALPHA_FACTOR => k[3],
        INV_ALPHA_FACTOR => 1.0 - k[3],
        _ => f32::NAN,
    }
}

/// Un dibujo con la mezcla `m` sobre `dst` (sin sujeción: destino de coma flotante).
pub fn mezclar(m: &Mezcla, src: [f32; 4], src1: [f32; 4], dst: [f32; 4], k: [f32; 4]) -> [f32; 4] {
    let mut out = dst;
    for c in 0..4 {
        if m.mask & (1 << c) == 0 {
            continue;
        }
        if !m.enable {
            out[c] = src[c];
            continue;
        }
        let (fs, fd, op) = if c == 3 {
            (m.src_a, m.dst_a, m.op_a)
        } else {
            (m.src, m.dst, m.op)
        };
        assert_eq!(op, OP_ADD);
        out[c] =
            factor(fs, c, src, src1, dst, k) * src[c] + factor(fd, c, src, src1, dst, k) * dst[c];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift: sin dependencias.
    struct Azar(u64);
    impl Azar {
        fn n(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn f(&mut self) -> f32 {
            (self.n() >> 40) as f32 / (1u64 << 24) as f32
        }
        fn v(&mut self) -> [f32; 4] {
            [self.f(), self.f(), self.f(), self.f()]
        }
        fn de(&mut self, l: &[i32]) -> i32 {
            l[(self.n() % l.len() as u64) as usize]
        }
    }

    const TODOS: [i32; 19] = [
        ZERO,
        ONE,
        SRC_COLOR,
        INV_SRC_COLOR,
        SRC_ALPHA,
        INV_SRC_ALPHA,
        DEST_ALPHA,
        INV_DEST_ALPHA,
        DEST_COLOR,
        INV_DEST_COLOR,
        SRC_ALPHA_SAT,
        BLEND_FACTOR,
        INV_BLEND_FACTOR,
        SRC1_COLOR,
        INV_SRC1_COLOR,
        SRC1_ALPHA,
        INV_SRC1_ALPHA,
        ALPHA_FACTOR,
        INV_ALPHA_FACTOR,
    ];

    fn modo(r: &mut Azar) -> Mezcla {
        // Los de Scaleform primero, a menudo; luego cualquiera.
        let (src, dst) = match r.n() % 6 {
            0 => (SRC_ALPHA, INV_SRC_ALPHA),
            1 => (ONE, INV_SRC_ALPHA),
            2 => (r.de(&[ONE, SRC_ALPHA]), ONE),
            _ => (r.de(&TODOS), r.de(&TODOS)),
        };
        Mezcla {
            enable: r.n() % 10 != 0,
            logic: false,
            a2c: false,
            src,
            dst,
            op: OP_ADD,
            src_a: r.de(&TODOS),
            dst_a: r.de(&TODOS),
            op_a: OP_ADD,
            mask: if r.n() % 12 == 0 {
                0
            } else if r.n() % 20 == 0 {
                0x7
            } else {
                0xF
            },
        }
    }

    /// Millones de dibujos: la escena final del juego (todo en el destino)
    /// frente a escena sin interfaz + capa compuesta "over" premultiplicada.
    #[test]
    fn capa_igual_que_el_juego() {
        let mut r = Azar(0x9E37_79B9_7F4A_7C15);
        let (mut aceptados, mut rechazados) = (0u64, 0u64);
        for _ in 0..200_000 {
            let escena = r.v();
            let mut juego = escena;
            let mut capa = [0.0f32; 4];
            let mut fuera = false;
            for _ in 0..(1 + r.n() % 12) {
                let m = modo(&mut r);
                let (src, src1, k) = (r.v(), r.v(), r.v());
                match variante(&m) {
                    Ok(v) => {
                        aceptados += 1;
                        juego = mezclar(&m, src, src1, juego, k);
                        capa = mezclar(&v, src, src1, capa, k);
                    }
                    Err(_) => {
                        rechazados += 1;
                        // Ese dibujo iría al destino del juego: la prueba sigue solo con aceptados.
                        fuera = true;
                    }
                }
            }
            let _ = fuera;
            for c in 0..3 {
                let compuesto = capa[c] + escena[c] * (1.0 - capa[3]);
                assert!(
                    (compuesto - juego[c]).abs() < 1e-4,
                    "canal {c}: capa {compuesto} juego {}",
                    juego[c]
                );
            }
            assert!(
                capa[3] >= -1e-6 && capa[3] <= 1.0 + 1e-6,
                "alfa de la capa fuera de 0..1: {}",
                capa[3]
            );
        }
        assert!(
            aceptados > 300_000 && rechazados > 100_000,
            "{aceptados} {rechazados}"
        );
    }

    /// Un rechazo es de verdad no representable: para cada modo rechazado por
    /// Destino/Origen/Opaco hay un caso en que forzar la variante falla.
    #[test]
    fn rechazos_justificados() {
        let mut r = Azar(12345);
        for _ in 0..200_000 {
            let m = modo(&mut r);
            let Err(f) = variante(&m) else { continue };
            if !matches!(f, Fallo::Destino | Fallo::Origen | Fallo::Opaco) {
                continue;
            }
            // Variante forzada: misma mezcla de color, alfa como INV_SRC_ALPHA.
            let forzada = Mezcla {
                enable: true,
                src_a: ONE,
                dst_a: INV_SRC_ALPHA,
                mask: 0xF,
                ..m
            };
            let mut roto = false;
            for _ in 0..64 {
                let (escena, src, src1, k) = (r.v(), r.v(), r.v(), r.v());
                let juego = mezclar(&m, src, src1, escena, k);
                let capa = mezclar(&forzada, src, src1, [0.0; 4], k);
                if (0..3).any(|c| (capa[c] + escena[c] * (1.0 - capa[3]) - juego[c]).abs() > 1e-3) {
                    roto = true;
                    break;
                }
            }
            assert!(roto, "{m:?} rechazado ({f:?}) y sin embargo cuadra");
        }
    }

    /// Fallo inyectado: con el alfa de la capa mal (DestBlendAlpha=ONE), la prueba lo caza.
    #[test]
    fn nombres() {
        for i in 0..FALLOS {
            assert_eq!(Fallo::de(i) as usize, i);
            assert!(!Fallo::de(i).nombre().is_empty());
        }
    }

    #[test]
    fn caza_un_error_metido() {
        let m = Mezcla {
            enable: true,
            logic: false,
            a2c: false,
            src: SRC_ALPHA,
            dst: INV_SRC_ALPHA,
            op: OP_ADD,
            src_a: ONE,
            dst_a: ONE,
            op_a: OP_ADD,
            mask: 0xF,
        };
        let mala = Mezcla {
            src_a: ONE,
            dst_a: ONE,
            ..variante(&m).unwrap()
        };
        let escena = [0.3, 0.6, 0.9, 1.0];
        let (mut juego, mut capa) = (escena, [0.0; 4]);
        for s in [[1.0, 0.0, 0.0, 0.5], [0.0, 1.0, 0.0, 0.7]] {
            juego = mezclar(&m, s, s, juego, s);
            capa = mezclar(&mala, s, s, capa, s);
        }
        assert!((0..3).any(|c| (capa[c] + escena[c] * (1.0 - capa[3]) - juego[c]).abs() > 1e-3));
    }
}
