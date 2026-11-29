"""Same-host native comparison; see benchmarks/cross_language/README.md."""
import argparse, hashlib, json, os, platform, shutil, statistics, subprocess, time, uuid
from pathlib import Path

p=argparse.ArgumentParser()
for name in ['source','work','foster','swift','koka','rust']:
    p.add_argument('--'+name,required=True)
p.add_argument('--prepare-only',action='store_true')
p.add_argument('--measure-only',action='store_true')
a=p.parse_args()
source=Path(a.source).resolve(); work=Path(a.work).resolve(); work.mkdir(parents=True,exist_ok=True)
os.environ['FOSTER_NATIVE_CACHE_DIR']=str(work/'foster-runtime-cache')
# WSL's inherited PATH can scan Windows directories for absent tool aliases.
# Use the same native-only lookup path for every compiler and its subprocesses.
tool_dirs=[str(Path(shutil.which(x) or x).resolve().parent) for x in [a.rust,a.swift,a.koka,a.foster]]
os.environ['PATH']=os.pathsep.join(dict.fromkeys(tool_dirs+[str(Path.home()/'.cargo/bin'),'/usr/local/sbin','/usr/local/bin','/usr/sbin','/usr/bin','/sbin','/bin']))
langs=['foster','rust','swift','koka']; cases=['scalar','borrow_branch','owned_update','vector_update']; n=20_000_000
run_id=uuid.uuid4().hex[:12]
extensions=dict(zip(langs,['fos','rs','swift','kk']))
sha=lambda f:hashlib.sha256(Path(f).read_bytes()).hexdigest()
def invoke(command, cwd=None):
    start=time.perf_counter_ns()
    r=subprocess.run(command,cwd=cwd or work,text=True,capture_output=True,timeout=600)
    elapsed=(time.perf_counter_ns()-start)/1e6
    if r.returncode:
        raise RuntimeError(f'{command}\n{r.stdout}\n{r.stderr}')
    return elapsed,r.stdout.strip()
def original(case,lang):
    name=case.replace('_','-') if lang=='koka' else case
    return source/(name+'.'+extensions[lang])
def build(case,lang,sample):
    directory=work/'sources'/lang; directory.mkdir(parents=True,exist_ok=True)
    src=directory/(case.replace('_','-')+'-run'+run_id+'-sample'+str(sample)+'.'+extensions[lang])
    src.write_text(original(case,lang).read_text()+f'\n// Fresh entry module: {sample}\n')
    out=work/(case+'-'+lang)
    if lang=='foster': command=[a.foster,'build',str(src),'--native','-o',str(out)]
    if lang=='rust': command=[a.rust,'--crate-name','cross_bench','--edition=2024','-C','opt-level=3','-C','overflow-checks=yes',str(src),'-o',str(out)]
    if lang=='swift': command=[a.swift,'-O','-whole-module-optimization',str(src),'-o',str(out)]
    if lang=='koka': command=[a.koka,'-O2','--no-debug','--cc=gcc','--builddir='+str(work/'koka-cache'),'-o',str(out),src.name]
    elapsed,_=invoke(command,directory)
    return elapsed,command

def oracle(argc):
    seed=41+argc; state=seed; total=0; even=0; values=list(range(64)); vtotal=0
    for _ in range(n):
        slot=state%64; before=values[slot]; values[slot]=(before+state)%2147483647; vtotal+=before
        state=(state*48271)%2147483647; total+=state; even+=state%2==0
    return dict(scalar=str(total),owned_update=str(total),borrow_branch=str(seed*n+even),vector_update=str(vtotal))

if not a.measure_only:
    report={'runId':run_id,'nativePath':os.environ['PATH'],'platform':platform.platform(),'cpu':Path('/proc/cpuinfo').read_text().split('model name\t: ')[1].split('\n')[0], 'affinity':sorted(os.sched_getaffinity(0)), 'iterations':n,'arguments':vars(a),'versions':{},'sources':{},'cases':{}}
    for lang,command in [('fosterBuildRust',[a.rust,'--version']),('rust',[a.rust,'--version']),('swift',[a.swift,'--version']),('koka',[a.koka,'--version']),('gcc',['gcc','--version'])]:
        report['versions'][lang]=invoke(command)[1]
    report['fosterDriverSha256']=sha(a.foster)
    print('Computing independent Python checksums',flush=True)
    oracle_file=work/'oracle.json'
    if oracle_file.exists():
        cached=json.loads(oracle_file.read_text())
        assert cached['iterations']==n
        expected=cached['expected']
    else:
        expected={str(count):oracle(count) for count in [0,1,3]}
        oracle_file.write_text(json.dumps({'iterations':n,'expected':expected},indent=2))
    report['expected']=expected
    for case in cases:
        report['cases'][case]={}
        for lang in langs:
            report['sources'][str(original(case,lang))]=sha(original(case,lang))
            ms,command=build(case,lang,'warm')
            for argc in [0,1,3]:
                _,output=invoke([str(work/(case+'-'+lang))]+['x']*argc)
                assert output==expected[str(argc)][case],(case,lang,argc,output,expected[str(argc)][case])
            report['cases'][case][lang]={'warmBuildMs':ms,'buildMs':[],'runtimeMs':[],'command':command,'executableSha256':sha(work/(case+'-'+lang))}
            print('Validated',case,lang,flush=True)
    (work/'results.json').write_text(json.dumps(report,indent=2)+'\n')
    if a.prepare_only: raise SystemExit(0)
else:
    report=json.loads((work/'results.json').read_text())
    report['measurementRunId']=run_id
# No toolchain builds, validation or oracle calculation overlap measurements.
for ci,case in enumerate(cases):
    for sample in range(5):
        order=langs[(sample+ci)%4:]+langs[:(sample+ci)%4]
        for lang in order:
            ms,command=build(case,lang,sample)
            report['cases'][case][lang]['buildMs'].append(ms)
            report['cases'][case][lang]['command']=command
    print('Built',case,flush=True)
(work/'results.json').write_text(json.dumps(report,indent=2)+'\n')
for ci,case in enumerate(cases):
    for warm in range(2):
        for lang in langs:
            _,output=invoke([str(work/(case+'-'+lang))])
            assert output==report['expected']['0'][case]
    for sample in range(12):
        order=langs[(sample+ci)%4:]+langs[:(sample+ci)%4]
        for lang in order:
            ms,output=invoke([str(work/(case+'-'+lang))])
            assert output==report['expected']['0'][case],(case,lang,output)
            report['cases'][case][lang]['runtimeMs'].append(ms)
    for lang in langs:
        row=report['cases'][case][lang]
        row['medianBuildMs']=statistics.median(row['buildMs']);row['medianRuntimeMs']=statistics.median(row['runtimeMs'])
        row['executableSha256']=sha(work/(case+'-'+lang))
    print(case,{lang:round(report['cases'][case][lang]['medianRuntimeMs'],3) for lang in langs},flush=True)
    (work/'results.json').write_text(json.dumps(report,indent=2)+'\n')
