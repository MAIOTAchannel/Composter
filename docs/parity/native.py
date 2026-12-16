"""Run a Java probe against the locally unpacked official server, in an isolated temp world."""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EX = ROOT/".tools/server/ex"
if __name__ == "__main__":
    source = Path(sys.argv[1]).resolve()
    args = [str(Path(a).resolve()) if a != "@world" else a for a in sys.argv[2:]]
    jars = []
    for scope in ["versions", "libraries"]:
        for line in (EX/"META-INF"/(scope+".list")).read_text().splitlines():
            jars.append(str(EX/"META-INF"/scope/line.split("\t")[2]))
    java = ROOT/".tools/jdk-25/bin"/("java.exe" if os.name=="nt" else "java")
    with tempfile.TemporaryDirectory(prefix="composter-parity-oracle-") as cwd:
        subprocess.run([str(java) if java.exists() else "java","-Xmx2G","-cp",os.pathsep.join(jars),
                        str(source),*[cwd if a=="@world" else a for a in args]],cwd=cwd,check=True,timeout=900)
