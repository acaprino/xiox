# What we found in C:\Program Files (x86)\IObit\IObit Uninstaller\IObitUninstaler.exe

IObitUninstaler.exe is a program for Windows, built for x86 (32-bit). It looks like it was made with Delphi or C++Builder. Its internal names were removed (stripped), so most functions will have generated names.

Evidence ev_42583c9f0014a23c29f6521b9b9a12ecd88de7cf208e8aad42f9f70e9338e9e4.

```json
{
  "architecture": "x86",
  "bits": 32,
  "dotnet_arch": null,
  "entry_point": "0x9dcd78",
  "format": "pe",
  "format_name": "PE (Windows)",
  "kind": "executable",
  "libraries": [
    "ADVAPI32.DLL",
    "Advapi32.dll",
    "Kernel32.dll",
    "MSVCRT.DLL",
    "PluginHelper.dll",
    "ProductNews2.dll",
    "SysRest.dll",
    "advapi32.dll",
    "comctl32.dll",
    "comdlg32.dll",
    "crypt32.dll",
    "gdi32.dll",
    "kernel32.dll",
    "mpr.dll",
    "msimg32.dll",
    "msvcrt.dll",
    "netapi32.dll",
    "ole32.dll",
    "oleaut32.dll",
    "shell32.dll",
    "shlwapi.dll",
    "sqlite3.dll",
    "user32.dll",
    "userenv.dll",
    "version.dll",
    "wininet.dll",
    "winmm.dll",
    "winspool.drv",
    "wintrust.dll",
    "wsock32.dll",
    "wtsapi32.dll"
  ],
  "next_steps": [
    {
      "tool": "core_overview_show",
      "why": "a one-page summary: sections, imports, counts"
    },
    {
      "tool": "native_functions_list",
      "why": "every function we found"
    },
    {
      "tool": "native_strings_find",
      "why": "find text the program shows or uses"
    },
    {
      "tool": "native_function_study",
      "why": "a full dossier on one function (start with main or the entry point)"
    },
    {
      "tool": "core_feature_find",
      "why": "follow a word you see in the app to the code behind it"
    },
    {
      "tool": "native_pe_resources_list",
      "why": "icons, version information and the manifest"
    }
  ],
  "operating_system": "Windows",
  "plain_english": "IObitUninstaler.exe is a program for Windows, built for x86 (32-bit). It looks like it was made with Delphi or C++Builder. Its internal names were removed (stripped), so most functions will have generated names.",
  "recommended_toolsets": [
    "core",
    "native",
    "formats"
  ],
  "stripped": true,
  "symbol_table_stripped": true,
  "toolchain_hints": [
    {
      "category": "language",
      "evidence": "an .itext section",
      "id": "delphi",
      "label": "Delphi or C++Builder",
      "strength": "strong"
    }
  ]
}
```

## Ghidra

Deep mode: Ghidra has analysed C:\Program Files (x86)\IObit\IObit Uninstaller\IObitUninstaler.exe (9 min), so decompiling it is quick.
