// Ghidra Headless Post-Script for Switch Decomp Studio
// Exports decompiled C code, AArch64 disassembly, function metadata, strings, and symbols.
//@category SwitchStudio
//@author Switch Decomp Studio

import java.io.BufferedWriter;
import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.Iterator;
import java.io.Writer;
import ghidra.program.model.pcode.HighSymbol;
import ghidra.program.model.data.DataType;
import ghidra.program.model.data.DataTypeWriter;
import java.util.Set;

import ghidra.app.decompiler.DecompInterface;
import ghidra.app.decompiler.DecompileOptions;
import ghidra.app.decompiler.DecompileResults;
import ghidra.app.script.GhidraScript;
import ghidra.program.model.address.AddressSetView;
import ghidra.program.model.listing.Data;
import ghidra.program.model.listing.DataIterator;
import ghidra.program.model.listing.Function;
import ghidra.program.model.listing.FunctionIterator;
import ghidra.program.model.listing.Instruction;
import ghidra.program.model.listing.InstructionIterator;
import ghidra.program.model.mem.MemoryBlock;
import ghidra.program.model.symbol.Symbol;
import ghidra.program.model.symbol.SymbolIterator;

public class ExportSwitchDecomp extends GhidraScript {

    private static String jsonEscape(String s) {
        if (s == null) {
            return "";
        }
        StringBuilder sb = new StringBuilder(s.length() + 16);
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '"': sb.append("\\\""); break;
                case '\\': sb.append("\\\\"); break;
                case '\b': sb.append("\\b"); break;
                case '\f': sb.append("\\f"); break;
                case '\n': sb.append("\\n"); break;
                case '\r': sb.append("\\r"); break;
                case '\t': sb.append("\\t"); break;
                default:
                    if (c < 0x20 || c > 0x7E) {
                        sb.append(String.format("\\u%04x", (int) c));
                    } else {
                        sb.append(c);
                    }
            }
        }
        return sb.toString();
    }

    private static String safeFileName(String name) {
        String cleaned = name.replaceAll("[^a-zA-Z0-9._-]", "_");
        if (cleaned.length() > 64) {
            cleaned = cleaned.substring(0, 64);
        }
        if (cleaned.isEmpty()) {
            cleaned = "func";
        }
        return cleaned;
    }

    private static void writeText(File file, String content) throws Exception {
        try (BufferedWriter w = new BufferedWriter(
                new OutputStreamWriter(new FileOutputStream(file), StandardCharsets.UTF_8))) {
            w.write(content);
        }
    }

    @Override
    protected void run() throws Exception {
        String[] args = getScriptArgs();
        if (args.length < 1) {
            println("[SWITCH_STUDIO_ERROR] Missing output directory argument");
            return;
        }

        File outDir = new File(args[0]);
        int maxFunctions = args.length >= 2 ? Integer.parseInt(args[1]) : 500;
        int timeoutSec = args.length >= 3 ? Integer.parseInt(args[2]) : 30;
        boolean exportDisasm = args.length >= 4 ? Boolean.parseBoolean(args[3]) : true;

        File decompDir = new File(outDir, "decompiled");
        File disasmDir = new File(outDir, "disasm");
        outDir.mkdirs();
        decompDir.mkdirs();
        if (exportDisasm) {
            disasmDir.mkdirs();
        }

        println("[SWITCH_STUDIO_STAGE] Initializing Ghidra Decompiler...");

        DecompInterface decomp = new DecompInterface();
        DecompileOptions opts = new DecompileOptions();
        decomp.setOptions(opts);
        decomp.toggleCCode(true);
        decomp.toggleSyntaxTree(false);
        decomp.setSimplificationStyle("decompile");

        if (!decomp.openProgram(currentProgram)) {
            println("[SWITCH_STUDIO_ERROR] Failed to open program in DecompInterface");
            return;
        }

        try {
            // Collect functions
            List<Function> allFunctions = new ArrayList<>();
            FunctionIterator fIter = currentProgram.getFunctionManager().getFunctions(true);
            while (fIter.hasNext() && !monitor.isCancelled()) {
                allFunctions.add(fIter.next());
            }

            int totalFuncs = allFunctions.size();
            int targetDecomp = (maxFunctions <= 0 || maxFunctions > totalFuncs) ? totalFuncs : maxFunctions;
            println("[SWITCH_STUDIO_STAGE] Found " + totalFuncs + " functions. Decompiling " + targetDecomp + "...");

            StringBuilder funcsJson = new StringBuilder();
            Map<String, String> globals = new TreeMap<>();
            funcsJson.append("[\n");

            StringBuilder allC = new StringBuilder();
            allC.append("/* Auto-decompiled by Switch Decomp Studio + Ghidra */\n");
            allC.append("/* Program: ").append(currentProgram.getName()).append(" */\n");
            allC.append("/* Architecture: ").append(currentProgram.getLanguageID().getIdAsString()).append(" */\n\n");
            allC.append("#include <stdint.h>\n#include <stdbool.h>\n\n");

            int decompiledOk = 0;
            int decompiledFail = 0;

            for (int i = 0; i < totalFuncs && !monitor.isCancelled(); i++) {
                Function func = allFunctions.get(i);
                String addrStr = "0x" + func.getEntryPoint().toString();
                String name = func.getName();
                String sig = func.getPrototypeString(false, false);
                String callingConv = func.getCallingConventionName();
                long bodySize = func.getBody().getNumAddresses();
                boolean isThunk = func.isThunk();
                boolean isExternal = func.isExternal();

                Set<Function> callers = func.getCallingFunctions(monitor);
                Set<Function> callees = func.getCalledFunctions(monitor);
                int callerCount = callers != null ? callers.size() : 0;
                int calleeCount = callees != null ? callees.size() : 0;

                String cFileName = "";
                String asmFileName = "";
                boolean decompSuccess = false;
                String decompSig = "";

                if (i < targetDecomp && !isExternal) {
                    if (i % 10 == 0 || i == targetDecomp - 1) {
                        println("[SWITCH_STUDIO_PROGRESS] " + (i + 1) + "/" + targetDecomp + " " + name);
                    }

                    DecompileResults res = decomp.decompileFunction(func, timeoutSec, monitor);
                    if (res != null && res.decompileCompleted() && res.getDecompiledFunction() != null) {
                        String cCode = res.getDecompiledFunction().getC();
                        cFileName = func.getEntryPoint().toString() + "_" + safeFileName(name) + ".c";
                        String header = "/* Function: " + name + " @ " + addrStr + " (" + bodySize + " bytes) */\n";
                        writeText(new File(decompDir, cFileName), header + cCode);
                        String ds = res.getDecompiledFunction().getSignature();
                        decompSig = ds == null ? "" : ds;
                        // every global the decompiler used, with the type it gave it (the Build step declares them)
                        if (res.getHighFunction() != null) {
                            Iterator<HighSymbol> gs = res.getHighFunction().getGlobalSymbolMap().getSymbols();
                            while (gs.hasNext()) {
                                HighSymbol g = gs.next();
                                DataType dt = g.getDataType();
                                if (g.getName() == null || dt == null || globals.containsKey(g.getName())) continue;
                                globals.put(g.getName(), "{\"name\":\"" + jsonEscape(g.getName()) + "\",\"type\":\""
                                        + jsonEscape(dt.getDisplayName()) + "\",\"size\":" + dt.getLength() + "}");
                            }
                        }
                        allC.append(header).append(cCode).append("\n");
                        decompSuccess = true;
                        decompiledOk++;
                    } else {
                        decompiledFail++;
                    }

                    if (exportDisasm) {
                        asmFileName = func.getEntryPoint().toString() + ".asm";
                        StringBuilder asm = new StringBuilder();
                        asm.append("; Disassembly for ").append(name).append(" @ ").append(addrStr).append("\n");
                        AddressSetView body = func.getBody();
                        InstructionIterator insIter = currentProgram.getListing().getInstructions(body, true);
                        while (insIter.hasNext()) {
                            Instruction ins = insIter.next();
                            asm.append(String.format("0x%s:  %-10s %s\n",
                                    ins.getAddress().toString(),
                                    ins.getMnemonicString(),
                                    ins.toString().substring(ins.getMnemonicString().length()).trim()));
                        }
                        writeText(new File(disasmDir, asmFileName), asm.toString());
                    }
                }

                if (i > 0) {
                    funcsJson.append(",\n");
                }
                funcsJson.append("  {")
                        .append("\"name\":\"").append(jsonEscape(name)).append("\",")
                        .append("\"address\":\"").append(jsonEscape(addrStr)).append("\",")
                        .append("\"size\":").append(bodySize).append(",")
                        .append("\"signature\":\"").append(jsonEscape(sig)).append("\",")
                        .append("\"decomp_sig\":\"").append(jsonEscape(decompSig)).append("\",")
                        .append("\"calling_convention\":\"").append(jsonEscape(callingConv)).append("\",")
                        .append("\"is_thunk\":").append(isThunk).append(",")
                        .append("\"is_external\":").append(isExternal).append(",")
                        .append("\"callers\":").append(callerCount).append(",")
                        .append("\"callees\":").append(calleeCount).append(",")
                        .append("\"decompiled\":").append(decompSuccess).append(",")
                        .append("\"c_file\":\"").append(jsonEscape(cFileName)).append("\",")
                        .append("\"asm_file\":\"").append(jsonEscape(asmFileName)).append("\"")
                        .append("}");
            }
            funcsJson.append("\n]\n");
            writeText(new File(outDir, "functions.json"), funcsJson.toString());
            writeText(new File(outDir, "globals.json"), "[\n" + String.join(",\n", globals.values()) + "\n]\n");
            try (Writer tw = new OutputStreamWriter(new FileOutputStream(new File(outDir, "types.h")), StandardCharsets.UTF_8)) {
                new DataTypeWriter(currentProgram.getDataTypeManager(), tw).write(monitor);
            } catch (Exception e) {
                writeText(new File(outDir, "types.h"), "/* the data types could not be written: " + e + " */\n");
            }
            writeText(new File(outDir, "all_decompiled.c"), allC.toString());

            // Export defined strings (cap at 50,000 for responsive UI)
            println("[SWITCH_STUDIO_STAGE] Exporting defined strings...");
            StringBuilder stringsJson = new StringBuilder();
            stringsJson.append("[\n");
            int stringCount = 0;
            DataIterator strIter = currentProgram.getListing().getDefinedData(true);
            while (strIter.hasNext() && stringCount < 50000 && !monitor.isCancelled()) {
                Data d = strIter.next();
                if (!d.hasStringValue()) continue;
                Object val = d.getValue();
                if (val == null) continue;
                String text = val.toString();
                if (text.isEmpty()) continue;
                if (stringCount > 0) stringsJson.append(",\n");
                stringsJson.append("  {")
                        .append("\"address\":\"0x").append(jsonEscape(d.getAddress().toString())).append("\",")
                        .append("\"length\":").append(d.getLength()).append(",")
                        .append("\"value\":\"").append(jsonEscape(text)).append("\"")
                        .append("}");
                stringCount++;
            }
            stringsJson.append("\n]\n");
            writeText(new File(outDir, "strings.json"), stringsJson.toString());

            // Export symbols (cap at 50,000)
            println("[SWITCH_STUDIO_STAGE] Exporting symbols...");
            StringBuilder symsJson = new StringBuilder();
            symsJson.append("[\n");
            int symCount = 0;
            SymbolIterator symIter = currentProgram.getSymbolTable().getAllSymbols(true);
            while (symIter.hasNext() && symCount < 50000 && !monitor.isCancelled()) {
                Symbol sym = symIter.next();
                if (symCount > 0) symsJson.append(",\n");
                symsJson.append("  {")
                        .append("\"name\":\"").append(jsonEscape(sym.getName())).append("\",")
                        .append("\"address\":\"0x").append(jsonEscape(sym.getAddress().toString())).append("\",")
                        .append("\"type\":\"").append(jsonEscape(sym.getSymbolType().toString())).append("\",")
                        .append("\"source\":\"").append(jsonEscape(sym.getSource().toString())).append("\"")
                        .append("}");
                symCount++;
            }
            symsJson.append("\n]\n");
            writeText(new File(outDir, "symbols.json"), symsJson.toString());

            // Export metadata.json
            StringBuilder metaJson = new StringBuilder();
            metaJson.append("{\n");
            metaJson.append("  \"program_name\": \"").append(jsonEscape(currentProgram.getName())).append("\",\n");
            metaJson.append("  \"language_id\": \"").append(jsonEscape(currentProgram.getLanguageID().getIdAsString())).append("\",\n");
            metaJson.append("  \"compiler_spec\": \"").append(jsonEscape(currentProgram.getCompilerSpec().getCompilerSpecID().getIdAsString())).append("\",\n");
            metaJson.append("  \"image_base\": \"0x").append(jsonEscape(currentProgram.getImageBase().toString())).append("\",\n");
            metaJson.append("  \"total_functions\": ").append(totalFuncs).append(",\n");
            metaJson.append("  \"decompiled_ok\": ").append(decompiledOk).append(",\n");
            metaJson.append("  \"decompiled_fail\": ").append(decompiledFail).append(",\n");
            metaJson.append("  \"string_count\": ").append(stringCount).append(",\n");
            metaJson.append("  \"symbol_count\": ").append(symCount).append(",\n");
            metaJson.append("  \"memory_blocks\": [\n");
            MemoryBlock[] blocks = currentProgram.getMemory().getBlocks();
            for (int b = 0; b < blocks.length; b++) {
                MemoryBlock blk = blocks[b];
                if (b > 0) metaJson.append(",\n");
                metaJson.append("    {")
                        .append("\"name\":\"").append(jsonEscape(blk.getName())).append("\",")
                        .append("\"start\":\"0x").append(jsonEscape(blk.getStart().toString())).append("\",")
                        .append("\"size\":").append(blk.getSize()).append(",")
                        .append("\"r\":").append(blk.isRead()).append(",")
                        .append("\"w\":").append(blk.isWrite()).append(",")
                        .append("\"x\":").append(blk.isExecute())
                        .append("}");
            }
            metaJson.append("\n  ]\n}\n");
            writeText(new File(outDir, "metadata.json"), metaJson.toString());

            println("[SWITCH_STUDIO_DONE] Exported " + decompiledOk + " decompiled functions, "
                    + stringCount + " strings, " + symCount + " symbols.");
        } finally {
            decomp.dispose();
        }
    }
}
