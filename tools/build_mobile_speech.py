"""Build the optional, same-origin Chinese recognizer. No package scripts run.

Inputs, with pinned SHA-256, in SOURCE:
  vosk.tgz  https://registry.npmjs.org/vosk-browser/-/vosk-browser-0.0.8.tgz
  vosk-model-small-cn-0.22.zip  https://alphacephei.com/vosk/models/vosk-model-small-cn-0.22.zip
  apache.txt  https://www.apache.org/licenses/LICENSE-2.0.txt

Usage: python -B tools/build_mobile_speech.py SOURCE OUTPUT
OUTPUT is the speech folder alongside the relay's public folder.
"""
from pathlib import Path
import base64
import gzip
import hashlib
import io
import re
import sys
import tarfile
import zipfile

MODEL = 'vosk-model-small-cn-0.22'
NOTICE = """Vosk Browser 0.0.8 (https://github.com/ccoreilly/vosk-browser)
Vosk API and vosk-model-small-cn-0.22 (https://alphacephei.com/vosk/models)
Licensed under Apache License 2.0, reproduced below.
nx changes: standalone worker, CSP-compatible Embind adapters, fixed model URL,
progress events, explicit final result and no logging of recognition output.
The model is repackaged without changing its contents.

"""

# The prebuilt Emscripten glue generates three wrappers with Function().
# Keep the page and worker free of unsafe-eval. These closures implement the
# same argument conversion and destruction for the pinned Vosk bindings.
INVOKE = """
function craftInvokerFunction(name,types,klass,invoke,target){
  const method=types[1]!==null&&klass!==null,returns=types[0].name!=='void';
  const stack=types.slice(1).some(t=>t&&t.destructorFunction===undefined);
  return function(...args){
    if(args.length!==types.length-2)throwBindingError('Invalid argument count for '+name);
    const cleanup=stack?[]:null,params=types.slice(method?1:2);
    if(method)args.unshift(this);
    const wire=params.map((t,i)=>t.toWireType(cleanup,args[i]));
    const value=invoke(target,...wire);
    if(stack)runDestructors(cleanup);
    else params.forEach((t,i)=>{if(t.destructorFunction)t.destructorFunction(wire[i])});
    if(returns)return types[0].fromWireType(value);
  };
}
"""
CALLER = """
function __emval_get_method_caller(count,addresses){
  const [ret,...types]=__emval_lookupTypes(count,addresses);
  return __emval_addMethodCaller(function(handle,name,destructors,ptr){
    const values=types.map(t=>{const v=t.readValueFromPointer(ptr);ptr+=t.argPackAdvance;return v});
    const value=handle[name](...values);
    types.forEach((t,i)=>{if(t.deleteObject)t.deleteObject(values[i])});
    if(!ret.isVoid)return ret.toWireType(destructors,value);
  });
}
"""


def checked(path, pin):
    if hashlib.sha256(path.read_bytes()).hexdigest() != pin:
        raise ValueError(f'Unexpected source: {path.name}')
    return path


def bundle(source, dest):
    src = checked(source / (MODEL + '.zip'), '3af8b0e7e0f835ae9d414ce5df580237a3cfb08d586c9fbbb0f7ff29ad5b14ba')
    with zipfile.ZipFile(src) as archive, dest.open('wb') as output, \
            gzip.GzipFile(filename='', fileobj=output, mode='wb', mtime=0, compresslevel=6) as gz, \
            tarfile.open(fileobj=gz, mode='w|', format=tarfile.USTAR_FORMAT) as tar:
        for name in sorted(archive.namelist()):
            if name.endswith('/'):
                folder = tarfile.TarInfo('model/' + name.split('/', 1)[1])
                folder.type = tarfile.DIRTYPE
                folder.mode = 0o755
                tar.addfile(folder)
                continue
            data = archive.read(name)
            entry = tarfile.TarInfo('model/' + name.split('/', 1)[1])
            entry.size = len(data)
            tar.addfile(entry, io.BytesIO(data))


def worker(source, integrity, size):
    src = checked(source / 'vosk.tgz', 'fd16fc7e64c935d7a79cf07c8f67d84232b6485376a59144af8a234979a9a4b4')
    with tarfile.open(src) as tar:
        dist = tar.extractfile('package/dist/vosk.js').read()
    encoded = re.search(rb"var WorkerFactory = createBase64WorkerFactory\('([^']+)'", dist)[1]
    code = base64.b64decode(encoded, validate=True).decode().replace('\r\n', '\n')
    for start, end, replacement in (
        ('function createNamedFunction(name,body)', 'var emval_free_list=',
         'function createNamedFunction(name,body){return function(){return body.apply(this,arguments)}}'),
        ('function craftInvokerFunction(', 'function heap32VectorToArray(', INVOKE),
        ('function __emval_get_method_caller(', 'function __emval_incref(', CALLER),
    ):
        i = code.index(start)
        code = code[:i] + replacement + code[code.index(end, i):]
    # HTTP already caches the pinned archive. Avoid a second, expanded copy
    # in IndexedDB (often unavailable in embedded or private browsers).
    code = code.replace('this.Vosk.FS.mount(this.Vosk.IDBFS, {}, storagePath);', '')
    for mode in ('true', 'false'):
        code = code.replace(f'return this.Vosk.syncFilesystem({mode});', 'return;')
    # Signal exactly one final response. Regular endpoint results may precede it.
    i = code.index('this.recognizers.delete(recognizerId);')
    code = code[:i] + code[i:].replace('event: "result"', 'event: "finalresult"', 1)
    # Stream progress (an integrity option on fetch buffers the entire response).
    # Check the digest over the exact MEMFS bytes before the archive is opened.
    code = code.replace('yield fetch(url)', 'yield fetch(new URL("model.tar.gz",location.href),'
                        '{credentials:"omit",redirect:"error"})')
    code = code.replace('let bytesWritten=0;', 'let bytesWritten=0,last=-1;')
    code = code.replace('bytesWritten=bytesWritten+value.length;', '''
        bytesWritten+=value.length;
        const progress=Math.min(100,Math.floor(bytesWritten*100/MODEL_LENGTH));
        if(progress!==last)self.postMessage({event:"progress",progress:last=progress});
    ''')
    code = code.replace('MODEL_LENGTH', str(size))
    code = code.replace('yield extract(archivePath,localPath,true);', '''
        const entry=FS.lookupPath(archivePath).node;
        const digest=yield crypto.subtle.digest("SHA-256",entry.contents.subarray(0,entry.usedBytes));
        if(btoa(String.fromCharCode(...new Uint8Array(digest)))!=="''' + integrity + '''")
            throw Error("Unexpected model");
        yield extract(archivePath,localPath,true);
    ''')
    code = code.replace('this.Vosk.SetLogLevel(this.logger.getLogLevel());', 'this.Vosk.SetLogLevel(-1);')
    code = code.replace('const modelPath = storagePath + "/" + modelUrl.replace(/[\\W]/g, "_");',
                        'const modelPath = storagePath + "/cn_022_v1";')
    if 'new Function(' in code or 'new_(Function,' in code or integrity not in code:
        raise ValueError('Unexpected Emscripten glue')
    return '// Adapted from vosk-browser 0.0.8 for nx. See LICENSE.txt.\n' + code


# Smaller immutable requests keep completed parts in the browser HTTP cache.
# Keep at most three requests in flight, with one sequential reader for MEMFS.
PARTS = r"""
function nxDownloadModel(){
  const total=__SIZE__, step=1024*1024, count=Math.ceil(total/step);
  const jobs=[];
  let index=0,failed=false;
  async function part(i){
    for(let attempt=0; ;attempt++){
      if(failed)throw Error("Cancelled");
      const token=new AbortController();
      const timer=setTimeout(()=>token.abort(),90000);
      try{
        const response=await fetch(new URL("model-part-"+i,location.href),{
          credentials:"omit",redirect:"error",signal:token.signal
        });
        if(!response.ok)throw Error("Model part unavailable");
        const bytes=new Uint8Array(await response.arrayBuffer());
        if(bytes.length!==Math.min(step,total-i*step))throw Error("Incomplete model part");
        return bytes;
      }catch(error){
        if(attempt>=2)throw error;
        await new Promise(resolve=>setTimeout(resolve,400*(attempt+1)));
      }finally{
        clearTimeout(timer);
      }
    }
  }
  function schedule(i){
    if(i<count)jobs.push(part(i).then(bytes=>({bytes}),error=>({error})));
  }
  for(let i=0;i<3;i++)schedule(i);
  const body=new ReadableStream({
    async pull(controller){
      const job=await jobs.shift();
      if(job.error){failed=true;throw job.error}
      controller.enqueue(job.bytes);
      schedule(index+3);
      if(++index===count)controller.close();
    },
    cancel(){failed=true}
  });
  return new Response(body,{headers:{"Content-Length":String(total)}});
}
"""


def paged_worker(code, size):
    fetch = 'fetch(new URL("model.tar.gz",location.href),{credentials:"omit",redirect:"error"})'
    if code.count(fetch) != 1:
        raise ValueError('Unexpected model loader')
    return code.replace(fetch, 'nxDownloadModel()') + PARTS.replace('__SIZE__', str(size))


def build(source, output):
    dest = output / 'cn-022-v1'
    dest.mkdir(parents=True, exist_ok=True)
    model = dest / 'model.tar.gz'
    bundle(source, model)
    sri = base64.b64encode(hashlib.sha256(model.read_bytes()).digest()).decode()
    code = worker(source, sri, model.stat().st_size)
    (dest / 'recognizer.js').write_bytes(code.encode())
    (dest / 'recognizer-v2.js').write_bytes(paged_worker(code, model.stat().st_size).encode())
    license_file = checked(source / 'apache.txt', 'cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30')
    (dest / 'LICENSE.txt').write_bytes(NOTICE.encode() + license_file.read_bytes())
    for path in sorted(dest.iterdir()):
        print(path.name, path.stat().st_size, hashlib.sha256(path.read_bytes()).hexdigest())


if __name__ == '__main__':
    build(Path(sys.argv[1]), Path(sys.argv[2]))
