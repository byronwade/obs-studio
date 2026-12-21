"""Live endpoint regressions and isolated native Codex OAuth against loopback mocks."""
import base64
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import tempfile
import threading
import time
import urllib.parse
import urllib.request
from studio_verification import EXTERNAL, Gateway, HTTP, ROOT, auth_hash, write_report


def jwt(exp, plan='plus'):
    encode=lambda v:base64.urlsafe_b64encode(json.dumps(v).encode()).decode().rstrip('=')
    return encode(dict(alg='none'))+'.'+encode({'exp':exp,'email':'studio-fixture@example.test','https://api.openai.com/auth':{'chatgpt_account_id':'fixture-account','chatgpt_plan_type':plan}})+'.fixture'


def wait_for(page, expression, **kwargs):
    # Playwright's wait_for_function uses eval inside the page. Keep the real
    # production CSP enforced and poll through the debugger's evaluate instead.
    deadline=time.monotonic()+kwargs.get('timeout',30000)/1000
    while not page.evaluate(expression):
        assert time.monotonic()<deadline, 'Timed out: '+expression
        page.wait_for_timeout(50)


def main():
    original=auth_hash()
    report=dict(passed=False,checks=[],auth=[],scope='Native OAuth runtime, isolated synthetic credentials, loopback issuer; no real-account negative tests')
    def check(condition,label):
        assert condition,label
        report['checks'].append(label)
    vault=ROOT/'target/phase6-destinations.json'
    saved_vault=vault.read_bytes() if vault.exists() else None
    try:
        with tempfile.TemporaryDirectory(dir=EXTERNAL,prefix='auth-security-') as home:
            grants=[]
            class Issuer(BaseHTTPRequestHandler):
                def log_message(self,*_):pass
                def do_GET(self):
                    report.setdefault('mock_get_paths',[]).append(self.path.split('?')[0])
                    response=json.dumps(dict(models=[],data=[],accounts=[dict(id='fixture-account',workspace_backend_origin='https://chatgpt.com',account_routing_override='NO_CONSTRAINT')])).encode()
                    self.send_response(200);self.send_header('Content-Type','application/json');self.send_header('Content-Length',str(len(response)));self.end_headers();self.wfile.write(response)
                def do_POST(self):
                    body=self.rfile.read(min(int(self.headers.get('Content-Length','0')),65536))
                    params=urllib.parse.parse_qs(body.decode())
                    grant=params.get('grant_type',[''])[0]
                    if body.startswith(b'{'):
                        params=json.loads(body)
                        grant=params.get('grant_type','')
                    grants.append(dict(grant=grant,path=self.path,pkce_valid=False))
                    if grant=='authorization_code':
                        verifier=params.get('code_verifier',[''])[0]
                        actual=base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip('=')
                        grants[-1]['pkce_valid']=actual==challenge
                    response=json.dumps(dict(access_token=jwt(int(time.time())+3600),id_token=jwt(int(time.time())+3600),refresh_token='fixture-rotated-refresh',token_type='Bearer',expires_in=3600)).encode()
                    self.send_response(200);self.send_header('Content-Type','application/json');self.send_header('Content-Length',str(len(response)));self.end_headers();self.wfile.write(response)
            issuer=ThreadingHTTPServer(('127.0.0.1',0),Issuer)
            thread=threading.Thread(target=issuer.serve_forever,daemon=True);thread.start()
            env=dict(LOGICCUT_AUTH_HOME=home,CODEX_APP_SERVER_LOGIN_ISSUER=f'http://127.0.0.1:{issuer.server_port}',CODEX_REFRESH_TOKEN_URL_OVERRIDE=f'http://127.0.0.1:{issuer.server_port}/oauth/token',CODEX_REVOKE_TOKEN_URL_OVERRIDE=f'http://127.0.0.1:{issuer.server_port}/oauth/revoke',LOGICCUT_TEST_CHATGPT_BASE_URL=f'http://127.0.0.1:{issuer.server_port}')
            try:
                with Gateway('security',env=env) as app:
                    report['executable_sha256']=hashlib.sha256(app.exe.read_bytes()).hexdigest()
                    for token in ['', 'wrong-capability']:
                        check(app.request('bootstrap',token=token)[0]==401,'Missing or wrong capability returns 401: '+repr(token))
                    check(app.request('bootstrap',headers={'Origin':'https://evil.example'})[0]==403,'External Origin rejected with 403')
                    for host in ['evil.example',f'127.0.0.1:{app.port}.evil.example',f'127.0.0.1:{app.port+1}']:
                        check(app.request('bootstrap',headers={'Host':host})[0] in [400,403],'Exact Host validation: '+host)
                    for path in [r'C:\a\..\auth.json',r'\\server\share\movie.mp4',r'\\?\C:\movie.mp4',str(Path.home()/'.codex/auth.json')]:
                        check(app.request('logiccut_run',dict(preset='silence-trim',config=dict(file=path)))[0]==400,'Unsafe media path rejected: '+('UNC' if path.startswith('\\') else Path(path).name))
                    check(app.request('bootstrap',raw=b'x'*65537)[0]==413,'Oversized body returns 413')
                    check(app.request('bootstrap',raw=b'{invalid')[0]==400,'Invalid JSON returns 400')
                    check(app.request('tool',dict(tool='obs_import_scene_collection',arguments=dict(json_or_path=json.dumps(dict(sources=[dict(settings=dict(file=r'\\server\share\movie.mp4'))])))))[0]==400,'Serialized collection text cannot bypass recursive path validation')
                    with socket.create_connection(('127.0.0.1',app.port),timeout=5) as s:
                        s.sendall(f'POST /api HTTP/1.1\r\nHost: 127.0.0.1:{app.port}\r\nHost: evil.example\r\nContent-Length: 0\r\n\r\n'.encode())
                        check(b'400' in s.makefile('rb').readline(),'Duplicate Host rejected')
                    with HTTP.open(app.origin) as response:
                        csp=response.headers.get('Content-Security-Policy','')
                        check("script-src 'self'" in csp and 'unsafe-inline' not in csp.split('script-src')[1].split(';')[0],'Strict CSP header on UI')
                    secret='phase8-private-stream-secret'
                    target=app.api('destination_save',dict(name='Phase 8 private fixture',server_url='rtmp://127.0.0.1:9/live',stream_key=secret))['targets'][-1]
                    check(secret not in json.dumps(app.api('bootstrap')),'API masks stored stream keys')
                    check(secret not in vault.read_text(),'DPAPI vault contains no plaintext stream key')
                    app.api('destination_remove',dict(id=target['id']))
                    auth=Path(home)/'auth.json'
                    for label,content,connected in [('signed_out',None,False),('corrupt','{invalid',False),('invalid_token',json.dumps(dict(auth_mode='chatgpt',tokens=dict(access_token='invalid'))),False),('expired',json.dumps(dict(auth_mode='chatgpt',tokens=dict(access_token=jwt(1)))),False)]:
                        if content is None:auth.unlink(missing_ok=True)
                        else:auth.write_text(content)
                        status=app.api('subscription')
                        check(status['connected']==connected,'Isolated account state: '+label)
                        report['auth'].append(dict(case=label,status=status['status'],passed=True))
                    auth.unlink(missing_ok=True)
                    login=app.api('auth',dict(action='login_start'))
                    query=urllib.parse.parse_qs(urllib.parse.urlsplit(login['url']).query)
                    challenge=query['code_challenge'][0]
                    check(query['code_challenge_method']==['S256'] and len(challenge)>=43,'Native login generates S256 PKCE challenge')
                    check(len(query['state'][0])>=24,'Native login generates random CSRF state')
                    callback=query['redirect_uri'][0]
                    check(urllib.parse.urlsplit(callback).hostname=='127.0.0.1','OAuth callback binds numeric loopback')
                    try:HTTP.open(callback+'?'+urllib.parse.urlencode(dict(state='wrong-state',code='fixture')),timeout=5)
                    except urllib.error.HTTPError as e:check(e.code in [400,403],'OAuth callback rejects state mismatch')
                    check(not auth.exists() and not grants,'State mismatch causes no exchange or persistence')
                    try:HTTP.open(callback+'?'+urllib.parse.urlencode(dict(state=query['state'][0],code='fixture-code')),timeout=20).read()
                    except urllib.error.HTTPError as e:raise AssertionError(f'Fixture OAuth callback failed HTTP {e.code}') from None
                    deadline=time.monotonic()+10
                    while not auth.exists() and time.monotonic()<deadline:time.sleep(.1)
                    check(auth.exists() and any(g['pkce_valid'] for g in grants),'Real native code exchange verifies PKCE and persists isolated auth')
                    check(app.api('subscription')['connected'],'New isolated login displays connected')
                    report['auth'].append(dict(case='PKCE code exchange and persistence',passed=True,nonce='Native Codex authorization-code flow uses state and PKCE; no separate OIDC nonce parameter'))
                    # Force expiration only in the isolated fixture, then exercise native refresh.
                    auth.write_text(json.dumps(dict(auth_mode='chatgpt',last_refresh='2000-01-01T00:00:00Z',tokens=dict(access_token=jwt(1),id_token=jwt(1),refresh_token='fixture-refresh',account_id='fixture-account'))))
                    report['oauth_mock_grants']=grants
                    probe=app.api('subscription_probe')
                    check(any(g['grant']=='refresh_token' for g in grants),'Expired fixture refreshes through loopback token endpoint')
                    check('fixture-rotated-refresh' in auth.read_text(),'Refreshed credentials persisted only in fixture home')
                    check(probe['plan']=='plus' and probe['models'],'Native account plan and model catalog reported')
                    report['auth'].append(dict(case='expired refresh',passed=True,plan=probe['plan'],models=len(probe['models'])))
                    logged_out=app.api('auth',dict(action='logout'))
                    check(not logged_out['connected'] and not auth.exists(),'Studio logout removes only its isolated account')
                    report['auth'].append(dict(case='isolated Studio logout',passed=True))
                    # Browser renders malicious source names and AI prose as literal text.
                    from playwright.sync_api import sync_playwright
                    payload='<img src=x onerror="window.phase8Xss=1">'
                    app.tool('obs_create_scene',dict(name=payload))
                    with sync_playwright() as pw:
                        browser=pw.chromium.launch(headless=True,channel='msedge');page=browser.new_page()
                        page.goto(app.origin+'/#token='+app.token);wait_for(page,'window.studio?.state?.studio')
                        check(page.locator('#sceneList').get_by_text(payload,exact=True).count()>0 and page.evaluate('window.phase8Xss') is None,'Scene XSS is rendered as text without execution')
                        page.evaluate('studio.sendChat("list scenes")')
                        page.locator('.tool-card summary').click()
                        card_text=page.locator('.tool-card pre').text_content()
                        card_data=json.loads(card_text)
                        report['xss_card_evidence']=dict(literal_scene_name=payload,image_descendants=page.locator('.tool-card pre img').count(),script_executed=page.evaluate('window.phase8Xss') is not None)
                        check(any(scene['name']==payload for scene in card_data['result']['scenes']) and page.locator('.tool-card pre img').count()==0 and page.evaluate('window.phase8Xss') is None,'Untrusted tool results render as text in AI cards')
                        browser.close()
                    check('innerHTML' not in (ROOT/'studio-ui/studio.js').read_text(encoding='utf-8'),'Untrusted UI rendering uses DOM and textContent')
                    report['oauth_mock_grants']=grants
                check(secret not in app.logpath.read_text(errors='replace'),'Runtime logs contain no test stream key')
                check('fixture-refresh' not in app.logpath.read_text(errors='replace'),'Runtime logs contain no OAuth fixture token')
            finally:issuer.shutdown();issuer.server_close();thread.join(timeout=5)
        # Exercise the separate camera HTTP server as well as the control API.
        with Gateway('security-preview',live=True) as live:
            preview=live.api('preview')
            parts=urllib.parse.urlsplit(preview['preview_url'].replace('/preview.mjpg','/frame.jpg'))
            media_token=urllib.parse.parse_qs(parts.query)['token'][0]
            endpoint=f'{parts.scheme}://{parts.netloc}{parts.path}'
            def media_status(headers):
                try:
                    with HTTP.open(urllib.request.Request(endpoint,headers=headers),timeout=5) as response:return response.status
                except urllib.error.HTTPError as e:return e.code
            check(media_status({})==401,'Camera endpoint rejects missing capability')
            check(media_status({'X-Studio-Token':'bad'})==401,'Camera endpoint rejects bad capability')
            check(media_status({'X-Studio-Token':media_token,'Origin':'https://evil.example'})==403,'Camera endpoint rejects external Origin')
            check(media_status({'X-Studio-Token':media_token,'Host':'evil.example'})==403,'Camera endpoint rejects invalid Host')
            check(media_status({'X-Studio-Token':media_token,'Content-Length':'1'})==413,'Camera endpoint rejects request bodies')
            check(media_status({'X-Studio-Token':media_token})==200,'Authenticated camera snapshot succeeds')
        check(auth_hash()==original,'Shared real auth.json bytes unchanged')
        report['passed']=True
    finally:
        if saved_vault is None:vault.unlink(missing_ok=True)
        else:vault.write_bytes(saved_vault)
        report['real_auth_unchanged']=auth_hash()==original
        write_report('phase8-security.json',report)


if __name__=='__main__':main()
