//! TodoVice 67: perfilador por muestreo. Con `LARP_PERFIL=1` (o un archivo
//! `PERFIL.on` junto al núcleo), cada 10 s escribe en el registro:
//! - los hilos que más CPU gastaron (nombre, % de un núcleo);
//! - de los 3 más cargados y del hilo principal del juego, dónde estaban en
//!   cada muestra (250 por segundo): la función del juego (`larp-image+rva`,
//!   para mirarla en Ghidra) y la instrucción exacta en que estaba.
//!
//! Cada muestra para el hilo un instante (lo que tarda leer su pila), como
//! el volcado de pilas de los atascos.

use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, GetThreadTimes, OpenThread, THREAD_GET_CONTEXT,
    THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::crash::locate;

const CADA: Duration = Duration::from_millis(4);
const INFORME: Duration = Duration::from_secs(10);

struct Hilo {
    handle: HANDLE,
    nombre: String,
    cpu_antes: u64,
    cpu: u64,
    /// Muestras: función del juego más interna, e instrucción exacta.
    juego: HashMap<String, u32>,
    exacta: HashMap<String, u32>,
    muestras: u32,
}

// SAFETY: the handle is only used from the profiler's own thread.
unsafe impl Send for Hilo {}

fn encendido() -> bool {
    if std::env::var_os("LARP_PERFIL").is_some_and(|v| v != "0") {
        return true;
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("PERFIL.on")))
        .is_some_and(|f| f.exists())
}

/// Starts the sampling profiler if asked for.
pub fn perfil_si_se_pide() {
    if !encendido() {
        return;
    }
    let _ = std::thread::Builder::new().name("larp-perfil".into()).spawn(bucle);
    let _ = writeln!(std::io::stderr(), "larp: perfil: encendido (250 muestras/s, informe cada 10 s)");
}

fn cpu_de(h: HANDLE) -> u64 {
    let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut a, mut b, mut k, mut u) = (z, z, z, z);
    // SAFETY: four out-parameters of a live handle.
    if unsafe { GetThreadTimes(h, &mut a, &mut b, &mut k, &mut u) } == 0 {
        return 0;
    }
    let f = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    f(k) + f(u)
}

fn ids() -> Vec<u32> {
    // SAFETY: a snapshot of this process's threads.
    let (me, process, snapshot) =
        unsafe { (GetCurrentThreadId(), GetCurrentProcessId(), CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)) };
    let mut out = Vec::new();
    if snapshot == INVALID_HANDLE_VALUE {
        return out;
    }
    // SAFETY: zeroed is valid; its size is set before use.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: open snapshot, sized entry.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            out.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: ours.
    unsafe { CloseHandle(snapshot) };
    out
}

fn bucle() {
    let mut hilos: HashMap<u32, Hilo> = HashMap::new();
    let mut desde = Instant::now();
    let mut lista = Instant::now() - INFORME;
    let mut vigilados: Vec<u32> = Vec::new();
    loop {
        std::thread::sleep(CADA);
        // Each second: new threads, CPU used, and which to sample (the main
        // thread of the title and the 3 busiest).
        if lista.elapsed() >= Duration::from_secs(1) {
            lista = Instant::now();
            for id in ids() {
                hilos.entry(id).or_insert_with(|| {
                    // SAFETY: a thread of our own process.
                    let handle = unsafe {
                        OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id)
                    };
                    let cpu = if handle.is_null() { 0 } else { cpu_de(handle) };
                    Hilo {
                        handle,
                        nombre: if handle.is_null() { String::new() } else { crate::stacks::name_of(handle) },
                        cpu_antes: cpu,
                        cpu,
                        juego: HashMap::new(),
                        exacta: HashMap::new(),
                        muestras: 0,
                    }
                });
            }
            let mut carga: Vec<(u64, u32)> = Vec::new();
            for (id, h) in &mut hilos {
                if h.handle.is_null() {
                    continue;
                }
                let ahora = cpu_de(h.handle);
                carga.push((ahora.saturating_sub(h.cpu), *id));
                h.cpu = ahora;
            }
            carga.sort_unstable_by(|a, b| b.cmp(a));
            vigilados = carga.iter().take(3).map(|c| c.1).collect();
            if let Some((id, _)) = hilos.iter().find(|(_, h)| h.nombre == "title-main") {
                if !vigilados.contains(id) {
                    vigilados.push(*id);
                }
            }
        }
        for id in &vigilados {
            let Some(h) = hilos.get_mut(id) else { continue };
            if h.handle.is_null() {
                continue;
            }
            // Only where the thread is (its instruction pointer), never its
            // stack: unwinding a running thread at any instant read freed
            // memory and closed the game once (16/12, ntdll+0x443c1).
            let Some(hoja) = crate::stacks::pc_of(h.handle) else { continue };
            let frames = [hoja];
            h.muestras += 1;
            *h.exacta.entry(locate(hoja as usize)).or_insert(0) += 1;
            // The innermost frame in the title's code: the function to read in Ghidra.
            let juego = frames
                .iter()
                .map(|&pc| locate(pc as usize))
                .find(|s| s.starts_with("larp-image"))
                .unwrap_or_else(|| "(fuera del juego)".to_owned());
            *h.juego.entry(juego).or_insert(0) += 1;
        }
        if desde.elapsed() >= INFORME {
            informe(&mut hilos, desde.elapsed());
            desde = Instant::now();
        }
    }
}

fn informe(hilos: &mut HashMap<u32, Hilo>, tiempo: Duration) {
    let mut e = std::io::stderr().lock();
    let ns100 = tiempo.as_nanos() as f64 / 100.0;
    let mut carga: Vec<(f64, &u32, &Hilo)> =
        hilos.iter().map(|(id, h)| ((h.cpu.saturating_sub(h.cpu_antes)) as f64 / ns100 * 100.0, id, h)).collect();
    carga.sort_by(|a, b| b.0.total_cmp(&a.0));
    let _ = writeln!(e, "larp: perfil: hilos con más CPU en {:.0} s (100 % = un núcleo entero):", tiempo.as_secs_f64());
    for (pct, id, h) in carga.iter().take(12) {
        let _ = writeln!(e, "larp: perfil:   {pct:5.1} %  {id} \"{}\"", h.nombre);
    }
    for (id, h) in hilos.iter() {
        if h.muestras < 50 {
            continue;
        }
        let top = |m: &HashMap<String, u32>| {
            let mut v: Vec<_> = m.iter().collect();
            v.sort_by(|a, b| b.1.cmp(a.1));
            v.into_iter().take(12).map(|(k, n)| format!("{:.1}% {k}", f64::from(*n) * 100.0 / f64::from(h.muestras))).collect::<Vec<_>>()
        };
        let _ = writeln!(e, "larp: perfil: hilo {id} \"{}\" ({} muestras), funciones del juego: {}", h.nombre, h.muestras, top(&h.juego).join(" | "));
        let _ = writeln!(e, "larp: perfil: hilo {id} \"{}\" instrucción exacta: {}", h.nombre, top(&h.exacta).join(" | "));
    }
    for h in hilos.values_mut() {
        h.cpu_antes = h.cpu;
        h.juego.clear();
        h.exacta.clear();
        h.muestras = 0;
    }
}
