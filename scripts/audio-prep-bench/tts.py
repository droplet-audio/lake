import os
BENCH=os.environ.get('BENCH',os.path.expanduser('~/.cache/lake-audio-bench'))
# Needs sherpa-onnx 1.12.x: the 2.0 wheels have no espeak front end for Piper voices.
import sherpa_onnx, soundfile as sf, numpy as np, sys
d=BENCH+'/models/vits-piper-en_US-libritts_r-medium/'
cfg=sherpa_onnx.OfflineTtsConfig(model=sherpa_onnx.OfflineTtsModelConfig(vits=sherpa_onnx.OfflineTtsVitsModelConfig(model=d+'en_US-libritts_r-medium.onnx',tokens=d+'tokens.txt',data_dir=d+'espeak-ng-data'),num_threads=4))
tts=sherpa_onnx.OfflineTts(cfg)
lines=[l.strip() for l in open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'sentences.txt')) if l.strip()]
import os; os.makedirs('utt',exist_ok=True)
for i,l in enumerate(lines):
    sid=(i*37)%900
    a=tts.generate(l,sid=sid,speed=1.0)
    x=np.array(a.samples,dtype=np.float32)
    import scipy.signal as ss
    x=ss.resample_poly(x,320,441) if a.sample_rate==22050 else x if a.sample_rate!=16000 else x
    sf.write(f'utt/tts{i:02d}.wav',x,16000)
    open(f'utt/tts{i:02d}.txt','w').write(l)
print('done',tts.sample_rate)
