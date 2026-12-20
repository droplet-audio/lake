import os
BENCH=os.environ.get('BENCH',os.path.expanduser('~/.cache/lake-audio-bench'))
import sys, json, time, numpy as np, soundfile as sf, importlib
from asr import transcribe, wer
import variants
importlib.reload(variants)
scenes=sys.argv[1].split(','); vs=sys.argv[2].split(',')
res=json.load(open('results.json')) if __import__('os').path.exists('results.json') else {}
for sc in scenes:
    D=__import__('os').environ.get('SC','scenes'); y,_=sf.read(f'{D}/{sc}.flac',dtype='float32'); y=y.T; ref=open(f'{D}/{sc}.txt').read()
    for v in vs:
        t0=time.time(); x=getattr(variants,v)(y); dt=time.time()-t0
        sf.write(f'out/{D}.{sc}.{v}.wav',x,16000)
        hyp,kept=transcribe(x)
        w=wer(ref,hyp); res[f'{D}/{sc}|{v}']=dict(wer=w,kept=kept,words=len(hyp.split()),proc_s=dt)
        print(f'{sc:12s} {v:14s} WER {100*w:5.1f}%  words {len(hyp.split()):4d}  vad {kept:6.1f}s  proc {dt:5.2f}s',flush=True)
        json.dump(res,open('results.json','w'),indent=1)
