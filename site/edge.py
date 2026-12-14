import hashlib, sys, pathlib, urllib.request, concurrent.futures
base = pathlib.Path('public')
hosts = sys.argv[1:]
def verify(pair):
    host, file = pair
    relative=file.relative_to(base).as_posix()
    url=host.rstrip('/')+'/'+relative.removesuffix("index.html")
    with urllib.request.urlopen(urllib.request.Request(url,headers={'User-Agent':'Hotend site release check/1.0'}), timeout=14) as res:
        fetched=res.read()
        assert res.status==200,url
        assert fetched==file.read_bytes(),('content mismatch',url,len(fetched),file.stat().st_size)
        if file.name=='index.html':
            policy=res.headers.get('content-security-policy','')
            assert "script-src 'self'" in policy and 'unsafe-inline' not in policy,policy
            assert res.headers.get('strict-transport-security'), 'missing HSTS'
            assert res.headers.get('x-content-type-options')=='nosniff'
            print(url,res.status,hashlib.sha256(fetched).hexdigest(),res.headers.get('cf-cache-status',''))
        if file.name in ('bearing.py','bearing-mount.step'):
            assert 'attachment' in res.headers.get('Content-Disposition',''),url
    return len(fetched)
files=sorted(f for f in base.rglob('*') if f.is_file() and f.name!='_headers')
pairs=[(host,file) for i,host in enumerate(hosts) for file in files if i==0 or file.name in ['index.html','solid.webp','site.css','site.js','orbit.js','hotend.svg']]
with concurrent.futures.ThreadPoolExecutor(6) as executor:
    print(len(pairs),'HTTPS responses verified,',sum(executor.map(verify,pairs)),'bytes')
