import os
BENCH=os.environ.get('BENCH',os.path.expanduser('~/.cache/lake-audio-bench'))
import sherpa_onnx, numpy as np, re, jiwer
M=BENCH+'/models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/'
_rec=None
def rec():
    global _rec
    if _rec is None:
        _rec=sherpa_onnx.OfflineRecognizer.from_transducer(encoder=M+'encoder.int8.onnx',decoder=M+'decoder.int8.onnx',joiner=M+'joiner.int8.onnx',tokens=M+'tokens.txt',model_type='nemo_transducer',num_threads=4)
    return _rec
def normalize_rms(x,target=-20.0,maxdb=40.0):
    x=x.astype(np.float32).copy()
    rms=np.sqrt(np.mean(x.astype(np.float64)**2))
    if rms<1e-6: return x
    g=min(10**(target/20)/rms,10**(maxdb/20))
    y=x*g; a=np.abs(y); k=0.9
    m=a>k
    y[m]=np.sign(y[m])*np.minimum(k+0.1*np.tanh((a[m]-k)/0.1),0.999)
    return y
def vad_regions(x):
    c=sherpa_onnx.VadModelConfig()
    c.silero_vad.model=BENCH+'/models/silero_vad.onnx'; c.silero_vad.threshold=0.5
    c.silero_vad.min_silence_duration=0.5; c.silero_vad.min_speech_duration=0.25
    c.silero_vad.window_size=512; c.silero_vad.max_speech_duration=28.0
    c.sample_rate=16000; c.num_threads=1
    v=sherpa_onnx.VoiceActivityDetector(c,buffer_size_in_seconds=60)
    out=[]
    for i in range(0,len(x),512):
        ch=x[i:i+512]
        if len(ch)<512: ch=np.pad(ch,(0,512-len(ch)))
        v.accept_waveform(ch)
        while not v.empty():
            out.append((v.front.start,np.array(v.front.samples,dtype=np.float32))); v.pop()
    v.flush()
    while not v.empty():
        out.append((v.front.start,np.array(v.front.samples,dtype=np.float32))); v.pop()
    return out
def transcribe(x, normalize=True):
    """Lake's path: (normalize) -> silero VAD -> parakeet per region."""
    if normalize: x=normalize_rms(x)
    r=rec(); texts=[]; kept=0
    for st,seg in vad_regions(x):
        kept+=len(seg)
        s=r.create_stream(); s.accept_waveform(16000,seg); r.decode_stream(s)
        t=s.result.text.strip()
        if t: texts.append(t)
    return ' '.join(texts), kept/16000
def norm_text(t):
    t=t.lower().replace('-',' ')
    t=re.sub(r"[^a-z0-9' ]",' ',t)
    return ' '.join(t.split())
def wer(ref,hyp):
    r=norm_text(ref); h=norm_text(hyp)
    return jiwer.wer(r,h) if r else 0.0
