"""Linux desktop integration test. Requires WebKitWebDriver and a graphical session."""
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

bin_dir = Path(sys.argv[1]).resolve()
port = 19529


def request(path, payload=None, method='POST'):
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=20)
    conn.request(method, path, json.dumps(payload), {'Content-Type': 'application/json'})
    response = conn.getresponse()
    value = json.loads(response.read())['value']
    conn.close()
    assert response.status == 200, value
    return value


def wait_for(test):
    deadline = time.monotonic() + 16
    while time.monotonic() < deadline:
        try:
            if test():
                return
        except ConnectionRefusedError:
            pass
        time.sleep(.15)
    raise TimeoutError('Desktop condition not met')


with tempfile.TemporaryDirectory() as root:
    env = dict(os.environ, KORTEX_REGISTRY=str(Path(root)/'registry.db'), TAURI_WEBVIEW_AUTOMATION='true')
    project = Path(root)/'atlas'
    project.mkdir()
    source = project/'demo.py'
    source.write_text('def greet(name):\n    return name\n\ndef main():\n    return greet("reader")\n')
    index = [bin_dir/'kortex', 'index', project, '--verify']
    subprocess.run(index, env=env, check=True)
    driver = subprocess.Popen(['WebKitWebDriver', f'--port={port}'], env=env)
    session = None
    try:
        wait_for(lambda: driver.poll() is None and request('/status', method='GET')['ready'])
        opts = {'binary': str(bin_dir/'kortex-viewer')}
        session = '/session/' + request('/session', {'capabilities': {'alwaysMatch': {'webkitgtk:browserOptions': opts}}})['sessionId']

        def js(script):
            return request(session+'/execute/sync', {'script': script, 'args': []})

        wait_for(lambda: js('return typeof nodes !== "undefined" && nodes.length===4'))
        proof = js('''return (async()=>{
          await selectNode(nodes.find(n=>n.name==='main')); $('pin').click();
          await selectNode(nodes.find(n=>n.name==='greet')); await analyze('trace');
          const trace=$('analysis').innerText; await analyze('impact');
          const impact=$('analysis').innerText; await focusGraph(); $('theme').click();
          return [trace,impact,$('source').innerText,$('counts').innerText,document.body.className]
        })()''')
        assert 'CALLS' in proof[0] and '1 direct' in proof[1] and 'return greet' in proof[2], proof
        assert '4 nodes' in proof[3] and proof[4]=='light', proof
        js("$('search').value='greet';$('search').oninput()")
        wait_for(lambda: js("return $('results').firstChild?.textContent.startsWith('greet') && $('results').children.length < 4"))
        source.write_text(source.read_text()+'\ndef secondary(): return main()\n')
        subprocess.run(index, env=env, check=True)
        wait_for(lambda: js("return nodes.some(n=>n.name==='secondary')"))
        print('Native graph, source, search, trace, impact, theme and live refresh passed')
    finally:
        try:
            if session:
                request(session, method='DELETE')
        finally:
            driver.terminate()
            driver.wait(timeout=10)
