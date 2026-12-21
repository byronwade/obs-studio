import os, sys, json, time, subprocess, hashlib, urllib.request, urllib.parse, statistics, re
from pathlib import Path
from datetime import datetime, timezone
ROOT=Path(__file__).resolve().parents[1]
EXE=ROOT/'target/release/logiccut-studio.exe'
HTTP=urllib.request.build_opener(urllib.request.ProxyHandler({}))
FLAGS=subprocess.CREATE_NO_WINDOW

def wait_for(page, expression, **kwargs):
    # Playwright's wait_for_function uses eval inside the page. Keep the real
    # production CSP enforced and poll through the debugger's evaluate instead.
    deadline=time.monotonic()+kwargs.get('timeout',30000)/1000
    while not page.evaluate(expression):
        assert time.monotonic()<deadline, 'Timed out: '+expression
        page.wait_for_timeout(50)


def inventory():
    files=[]
    for base in [ROOT/'crates',ROOT/'studio-ui']:
        for p in sorted(base.rglob('*')):
            if not p.is_file() or any(v in p.parts for v in ['gen','__pycache__']): continue
            raw=p.read_bytes()
            lines=len(raw.decode('utf-8',errors='replace').splitlines()) if p.suffix not in ['.woff2','.png','.ico'] else 0
            files.append(dict(path=p.relative_to(ROOT).as_posix(),bytes=len(raw),lines=lines,sha256=hashlib.sha256(raw).hexdigest()))
    return dict(crates=len(list((ROOT/'crates').glob('*/Cargo.toml'))),files=len(files),lines=sum(f['lines'] for f in files),manifest=files)

def measure(label):
    report=dict(label=label,recorded_at=datetime.now(timezone.utc).isoformat(),binary_bytes=EXE.stat().st_size,binary_sha256=hashlib.sha256(EXE.read_bytes()).hexdigest(),counts=inventory())
    meta=ROOT/'target/phase6-server.json'; meta.unlink(missing_ok=True)
    log=(Path(r'C:/Users/bcw19/agent-tools/phase8-20261221')/f'benchmark-{label}-runtime.log').open('w')
    start=time.perf_counter(); child=subprocess.Popen([str(EXE),'--serve-ui','--phase6-live'],cwd=ROOT,stdout=log,stderr=log,creationflags=FLAGS)
    api=None
    try:
        while not meta.exists() or meta.stat().st_size==0:
            assert child.poll() is None and time.perf_counter()-start<90,'Startup failed'
            time.sleep(.01)
        parts=urllib.parse.urlsplit(json.loads(meta.read_text())['url']); token=urllib.parse.parse_qs(parts.fragment)['token'][0]; origin=f'{parts.scheme}://{parts.netloc}'
        with HTTP.open(origin,timeout=10) as r: assert r.status==200
        report['cold_startup_http_ready_ms']=round((time.perf_counter()-start)*1000,3)
        def api(op,args=None):
            req=urllib.request.Request(origin+'/api',data=json.dumps(dict(op=op,args=args or {})).encode(),headers={'Content-Type':'application/json','X-Studio-Token':token})
            value=json.load(HTTP.open(req,timeout=90)); assert value['ok'], value
            return value['result']
        from playwright.sync_api import sync_playwright
        with sync_playwright() as pw:
            browser=pw.chromium.launch(headless=True,channel="msedge")
            page=browser.new_page(viewport=dict(width=1440,height=900))
            page.goto(origin+'/#token='+token,wait_until='domcontentloaded')
            wait_for(page,'window.studio?.state?.studio')
            wait_for(page,'performance.getEntriesByType("paint").some(p=>p.name==="first-contentful-paint")')
            report['ui_paint_ms']=page.evaluate('Object.fromEntries(performance.getEntriesByType("paint").map(p=>[p.name,p.startTime]))')
            report['ui_paint_method']='Headless Microsoft Edge Chromium local HTTP navigation; browser PerformancePaintTiming'
            page.wait_for_timeout(4000)
            preview=api('preview')
            assert preview.get('obs_live') and preview.get('has_non_black_frame') and preview.get('fps',0)>=20 and preview.get('encode_errors')==0 and preview.get('encoded_frames',0)>=60 and preview.get('avg_encode_ms',0)>0,'Benchmark requires healthy real camera frames'
            report['preview']={k:v for k,v in preview.items() if k in ['fps','avg_encode_ms','p95_encode_ms','avg_callback_us','max_callback_us','encode_errors','encoded_frames','has_non_black_frame','frame_age_ms','non_black_age_ms','obs_live','capture_width','capture_height']}
            resources=subprocess.run(['powershell','-NoProfile','-Command',f'Get-Process -Id {child.pid} | Select-Object WorkingSet64,PrivateMemorySize64,Threads | ConvertTo-Json -Depth 1'],capture_output=True,text=True,creationflags=FLAGS)
            mem=json.loads(resources.stdout);report['working_set_mb']=mem['WorkingSet64']/1048576
            report['heap_profile']=api('memory_profile')
            report['preview_pipeline_stage_latency_ms']=float(preview.get('avg_encode_ms',0))+float(preview.get('avg_callback_us',0))/1000
            report['latency_method']='Measured callback duration plus JPEG encode duration; excludes camera exposure, USB and compositor/display latency'
            browser.close()
    finally:
        if api:
            try: api('shutdown')
            except Exception: pass
        try: child.wait(timeout=25)
        except subprocess.TimeoutExpired: child.terminate();child.wait(timeout=10)
        log.close();report['exit_code']=child.returncode
    (ROOT/f'target/phase8-{label}.json').write_text(json.dumps(report,indent=2))
    print(json.dumps({k:v for k,v in report.items() if k!='counts'},indent=2),flush=True)

if __name__=='__main__':
    label=sys.argv[1] if len(sys.argv)>1 else 'after'
    if label not in ['baseline','after']:raise SystemExit('Use baseline or after')
    if label=='baseline' and (ROOT/'target/phase8-baseline.json').exists():raise SystemExit('Baseline already exists; preserve the Phase 6 evidence')
    measure(label)
