//! TodoVice 67: trucos del menú F1. El lanzador escribe órdenes (una por línea) en
//! `%TEMP%\TodoVice67-trucos.txt`; este hilo las lee cada 100 ms, borra el archivo y las aplica.
//! En pruebas: las funciones del juego aún no están localizadas (Ghidra), solo se registran.

use std::sync::atomic::{AtomicBool, Ordering};

pub fn iniciar() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new().name("todovice-trucos".into()).spawn(|| {
        let ruta = std::env::temp_dir().join("TodoVice67-trucos.txt");
        loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let Ok(texto) = std::fs::read_to_string(&ruta) else { continue };
            let _ = std::fs::remove_file(&ruta);
            for linea in texto.lines().map(str::trim).filter(|l| !l.is_empty()) {
                tracing::info!("trucos: orden {linea}");
                aplicar(linea);
            }
        }
    });
}

fn aplicar(linea: &str) {
    let (clave, valor) = linea.split_once('=').unwrap_or((linea, ""));
    match clave.trim() {
        "invencible" => invencible(matches!(valor.trim(), "1" | "true" | "si" | "on")),
        "dinero" => match valor.trim().parse::<u64>() {
            Ok(n) => dinero(n),
            Err(_) => tracing::info!("trucos: cantidad de dinero no válida: {valor}"),
        },
        "armas" => armas(),
        "vehiculo" => vehiculo(valor.trim()),
        otro => tracing::info!("trucos: orden desconocida: {otro}"),
    }
}

pub fn invencible(activo: bool) {
    tracing::info!("trucos: invencible({activo}) todavía no está conectado al juego");
}

pub fn dinero(cantidad: u64) {
    tracing::info!("trucos: dinero({cantidad}) todavía no está conectado al juego");
}

pub fn armas() {
    tracing::info!("trucos: armas todavía no está conectado al juego");
}

pub fn vehiculo(modelo: &str) {
    tracing::info!("trucos: vehiculo({modelo}) todavía no está conectado al juego");
}
