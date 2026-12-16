// TvAnaliza.java - post-script de Ghidra headless (TodoVice 67).
// Lee ghidra-pedido.txt (junto al script o en el directorio actual) y escribe ghidra-salida.txt.
// Pedidos (una línea cada uno, '#' = comentario):
//   rva:0x1234      -> descompila la función que contiene esa RVA (límites desde .pdata) y lista sus instrucciones
//   str:texto       -> busca apariciones de la cadena (ASCII y UTF-16LE)
//   hash:NOMBRE     -> joaat(minúsculas) y busca la constante de 32 bits LE (máx. 30)
//   hex:XXXXXXXX    -> busca un valor de 32 bits LE crudo (máx. 30)
//   xref:0x1234     -> llamadas E8 rel32 hacia esa RVA, con la función que las contiene (máx. 50)
// @category TodoVice
import ghidra.app.script.GhidraScript;
import ghidra.app.decompiler.*;
import ghidra.program.model.address.*;
import ghidra.program.model.listing.*;
import ghidra.program.model.mem.*;
import ghidra.program.model.symbol.SourceType;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

public class TvAnaliza extends GhidraScript {
    private long base;
    private long[] pBeg = new long[0], pEnd = new long[0];
    private PrintWriter out;

    @Override
    public void run() throws Exception {
        base = currentProgram.getImageBase().getOffset();
        File dir = getSourceFile() != null ? new File(getSourceFile().getParentFile().getAbsolutePath()) : new File(".");
        File in = new File(dir, "ghidra-pedido.txt");
        if (!in.exists()) in = new File("ghidra-pedido.txt");
        File outF = new File(in.getAbsoluteFile().getParentFile(), "ghidra-salida.txt");
        out = new PrintWriter(new OutputStreamWriter(new FileOutputStream(outF), StandardCharsets.UTF_8));
        try {
            cargaPdata();
            out.println("# imagen base 0x" + Long.toHexString(base) + ", entradas .pdata: " + pBeg.length);
            for (String raw : Files.readAllLines(in.toPath(), StandardCharsets.UTF_8)) {
                String l = raw.trim();
                if (l.isEmpty() || l.startsWith("#")) continue;
                out.println("==== " + l);
                try {
                    int c = l.indexOf(':');
                    String k = c < 0 ? "" : l.substring(0, c).toLowerCase(), v = c < 0 ? l : l.substring(c + 1).trim();
                    switch (k) {
                        case "rva": pedidoRva(parse(v)); break;
                        case "str": pedidoStr(v); break;
                        case "hash": { int h = joaat(v); out.println("joaat(\"" + v.toLowerCase() + "\") = 0x" + hex8(h)); buscaValor(h, 30); break; }
                        case "hex": buscaValor((int) Long.parseLong(v.replace("0x", "").replace("0X", ""), 16), 30); break;
                        case "xref": pedidoXref(parse(v), 50); break;
                        default: out.println("pedido desconocido");
                    }
                } catch (Exception e) { out.println("ERROR: " + e); }
                out.flush();
            }
        } finally { out.close(); }
        println("TvAnaliza: salida en " + outF.getAbsolutePath());
    }

    static long parse(String s) { s = s.trim().toLowerCase(); if (s.startsWith("0x")) s = s.substring(2); return Long.parseLong(s, 16); }
    static String hex8(int v) { return String.format("%08X", v); }
    Address addr(long rva) { return currentProgram.getAddressFactory().getDefaultAddressSpace().getAddress(base + rva); }

    static int joaat(String s) {
        int h = 0;
        for (byte b : s.toLowerCase().getBytes(StandardCharsets.UTF_8)) { h += (b & 0xFF); h += (h << 10); h ^= (h >>> 6); }
        h += (h << 3); h ^= (h >>> 11); h += (h << 15);
        return h;
    }

    // ---- .pdata: RUNTIME_FUNCTION {begin, end, unwind} (RVAs de 32 bits) ----
    void cargaPdata() throws Exception {
        Memory mem = currentProgram.getMemory();
        MemoryBlock pb = mem.getBlock(".pdata");
        if (pb == null) { out.println("# AVISO: no hay bloque .pdata"); return; }
        int n = (int) (pb.getSize() / 12);
        byte[] buf = new byte[n * 12];
        pb.getBytes(pb.getStart(), buf);
        List<long[]> l = new ArrayList<>();
        for (int i = 0; i < n; i++) {
            long b = le32(buf, i * 12) & 0xFFFFFFFFL, e = le32(buf, i * 12 + 4) & 0xFFFFFFFFL;
            if (b == 0 || e <= b) continue;
            l.add(new long[]{b, e});
        }
        l.sort(Comparator.comparingLong(a -> a[0]));
        pBeg = new long[l.size()]; pEnd = new long[l.size()];
        for (int i = 0; i < l.size(); i++) { pBeg[i] = l.get(i)[0]; pEnd[i] = l.get(i)[1]; }
    }
    static int le32(byte[] b, int o) { return (b[o] & 0xFF) | (b[o+1] & 0xFF) << 8 | (b[o+2] & 0xFF) << 16 | (b[o+3] & 0xFF) << 24; }

    /** índice .pdata que contiene rva, o -1 */
    int pdataDe(long rva) {
        int lo = 0, hi = pBeg.length - 1, r = -1;
        while (lo <= hi) { int m = (lo + hi) >>> 1; if (pBeg[m] <= rva) { r = m; lo = m + 1; } else hi = m - 1; }
        return (r >= 0 && rva < pEnd[r]) ? r : -1;
    }
    String funcDe(long rva) {
        int i = pdataDe(rva);
        if (i >= 0) return "func 0x" + Long.toHexString(pBeg[i]) + (pBeg[i] != rva ? "+0x" + Long.toHexString(rva - pBeg[i]) : "");
        Function f = currentProgram.getFunctionManager().getFunctionContaining(addr(rva));
        return f != null ? "func 0x" + Long.toHexString(f.getEntryPoint().getOffset() - base) + " (gestor)" : "sin función (.pdata)";
    }
    String bloque(Address a) { MemoryBlock b = currentProgram.getMemory().getBlock(a); return b == null ? "?" : b.getName(); }

    // ---- rva: ----
    void pedidoRva(long rva) throws Exception {
        int i = pdataDe(rva);
        Function f;
        if (i >= 0) {
            Address st = addr(pBeg[i]);
            f = getFunctionAt(st);
            if (f == null) {
                disassemble(st);
                f = createFunction(st, null);
                if (f == null) { // forzar cuerpo con los límites de .pdata
                    AddressSet body = new AddressSet(st, addr(pEnd[i] - 1));
                    f = currentProgram.getFunctionManager().createFunction(null, st, body, SourceType.ANALYSIS);
                }
            }
            out.println("pdata: 0x" + Long.toHexString(pBeg[i]) + " - 0x" + Long.toHexString(pEnd[i]));
        } else {
            f = getFunctionContaining(addr(rva));
            if (f == null) {
                // Función hoja (sin .pdata): es destino de una llamada, se crea ahí mismo.
                disassemble(addr(rva));
                f = createFunction(addr(rva), null);
            }
            out.println("AVISO: RVA fuera de .pdata (función hoja, creada en esa dirección)");
        }
        if (f == null) { out.println("no se pudo crear la función"); return; }
        long fs = f.getEntryPoint().getOffset() - base;
        out.println("función " + f.getName() + " en RVA 0x" + Long.toHexString(fs));
        DecompInterface di = new DecompInterface();
        try {
            di.openProgram(currentProgram);
            DecompileResults r = di.decompileFunction(f, 120, monitor);
            if (r != null && r.decompileCompleted()) out.println(r.getDecompiledFunction().getC());
            else out.println("descompilación fallida: " + (r == null ? "null" : r.getErrorMessage()));
        } finally { di.dispose(); }
        out.println("-- instrucciones");
        InstructionIterator it = currentProgram.getListing().getInstructions(f.getBody(), true);
        int n = 0;
        while (it.hasNext() && n < 4000) {
            Instruction ins = it.next();
            out.println(String.format("  %08x  %s", ins.getAddress().getOffset() - base, ins.toString()));
            n++;
        }
    }

    // ---- str: ----
    void pedidoStr(String s) throws Exception {
        int tot = 0;
        tot += buscaBytes(s.getBytes(StandardCharsets.US_ASCII), "ascii", 30);
        tot += buscaBytes(s.getBytes(StandardCharsets.UTF_16LE), "utf16", 30);
        if (tot == 0) out.println("sin resultados");
    }

    int buscaBytes(byte[] pat, String etiq, int max) throws Exception {
        Memory mem = currentProgram.getMemory();
        int n = 0;
        for (MemoryBlock b : mem.getBlocks()) {
            if (!b.isInitialized()) continue;
            Address a = b.getStart();
            while (a != null && n < max && !monitor.isCancelled()) {
                a = mem.findBytes(a, b.getEnd(), pat, null, true, monitor);
                if (a == null) break;
                long rva = a.getOffset() - base;
                out.println(String.format("  [%s] 0x%x  %s  %s", etiq, rva, b.getName(), b.isExecute() ? funcDe(rva) : "datos"));
                n++;
                a = a.add(1);
            }
            if (n >= max) { out.println("  ... (límite " + max + ")"); break; }
        }
        return n;
    }

    void buscaValor(int v, int max) throws Exception {
        byte[] p = {(byte) v, (byte) (v >>> 8), (byte) (v >>> 16), (byte) (v >>> 24)};
        out.println("valor 0x" + hex8(v) + " bytes LE " + String.format("%02x %02x %02x %02x", p[0], p[1], p[2], p[3]));
        if (buscaBytes(p, "u32", max) == 0) out.println("sin resultados");
    }

    // ---- xref: llamadas E8 rel32 ----
    void pedidoXref(long target, int max) throws Exception {
        Memory mem = currentProgram.getMemory();
        int n = 0;
        for (MemoryBlock b : mem.getBlocks()) {
            if (!b.isInitialized() || !b.isExecute()) continue;
            long sz = b.getSize();
            byte[] buf = new byte[(int) Math.min(sz, Integer.MAX_VALUE - 16)];
            b.getBytes(b.getStart(), buf);
            long bRva = b.getStart().getOffset() - base;
            for (int i = 0; i + 5 <= buf.length && n < max; i++) {
                if ((buf[i] & 0xFF) != 0xE8) continue;
                long site = bRva + i;
                long dest = site + 5 + le32(buf, i + 1);
                if (dest != target) continue;
                out.println(String.format("  call en 0x%x  %s", site, funcDe(site)));
                n++;
            }
            if (n >= max) { out.println("  ... (límite " + max + ")"); break; }
        }
        if (n == 0) out.println("sin llamadas directas E8 (puede ser llamada indirecta o tabla)");
    }
}
