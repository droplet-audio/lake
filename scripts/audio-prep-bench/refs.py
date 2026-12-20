import os
BENCH=os.environ.get('BENCH',os.path.expanduser('~/.cache/lake-audio-bench'))
import soundfile as sf, numpy as np, glob, scipy.signal as ss, json, os
from asr import *
os.makedirs('utt',exist_ok=True)
import subprocess
for f in glob.glob(BENCH+'/corpus/*.ogg')+[BENCH+'/corpus/jfk.flac']:
    b=os.path.basename(f).split('.')[0]
    if not b[0].isdigit() and b!='jfk': continue
    x,sr=sf.read(f,dtype='float32')
    if x.ndim>1: x=x.mean(1)
    x=ss.resample_poly(x,16000,sr) if sr!=16000 else x
    sf.write(f'utt/{b}.wav',x.astype(np.float32),16000)
    t,_=transcribe(x)
    open(f'utt/{b}.txt','w').write(t); print(b,t[:80])
