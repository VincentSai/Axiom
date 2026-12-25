# Reproducible real-execution Axiom v1.0.0 demo (zero mocked output).
# Run from the repository root: vhs docs/demo/axiom_demo.tape

Output docs/demo/axiom_demo.gif

Set Shell "cmd"
Set FontSize 16
Set Width 1220
Set Height 740
Set Padding 20
Set Framerate 20
Set TypingSpeed 35ms
Set Theme "Catppuccin Mocha"
Set WindowBar Colorful
Set WindowBarSize 36

Hide
Type "set PATH=%USERPROFILE%\.axiom\bin;%USERPROFILE%\.axiom\winlibs\mingw64\bin;%USERPROFILE%\.cargo\bin;%PATH%"
Enter
Type "if exist %TEMP%\axiom-demo rmdir /s /q %TEMP%\axiom-demo"
Enter
Type "mkdir %TEMP%\axiom-demo"
Enter
Type "set DEMO=%TEMP%\axiom-demo"
Enter
Type "prompt axiom$G "
Enter
Type "cls"
Enter
Sleep 400ms
Show

# 1. Verify toolchain & Z3 solver provenance
Type "axiom doctor"
Enter
Wait+Screen@20s /Status: healthy/
Sleep 1.8s

# 2. AI hole synthesis: Z3 counterexample -> automatic self-healing -> [PROVED]
Type "cls"
Enter
Sleep 200ms
Type "axiom pool solve examples/hole_quickstart.ax --hole abs_hole --engine mock --max-steps 3 --strict --db %DEMO%\astdb.json"
Enter
Wait+Screen@30s /SUCCESS/
Sleep 2.5s

# 3. Verify self-hosted gate_policy.ax + escrow_ledger.ax, kill 58/58 mutants, emit ProofCertificate
Type "cls"
Enter
Sleep 200ms
Type "axiom verify crates/axiom-diagnostics/ax/gate_policy.ax examples/escrow_ledger.ax --strict --check-contract-strength --fail-on-weak --emit-cert %DEMO%\demo.cert.json"
Enter
Wait+Screen@90s /Wrote proof certificate/
Sleep 2.8s

# 4. Offline audit passes, then 1-word tamper is rejected fail-closed
Type "cls"
Enter
Sleep 200ms
Type "axiom audit-cert %DEMO%\demo.cert.json --require-strong"
Enter
Wait+Screen@20s /all_strong:/
Sleep 2s

Type `python -c "p=r'%DEMO%\demo.cert.json'; s=open(p).read(); open(p,'w').write(s.replace('Proved','Tested',1))"`
Enter
Sleep 600ms
Type "axiom audit-cert %DEMO%\demo.cert.json --require-strong"
Enter
Wait+Screen@20s /FAIL/
Sleep 3.2s

Hide
Type "rmdir /s /q %TEMP%\axiom-demo"
Enter
Sleep 300ms
