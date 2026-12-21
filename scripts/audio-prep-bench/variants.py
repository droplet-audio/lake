import os
BENCH=os.environ.get('BENCH',os.path.expanduser('~/.cache/lake-audio-bench'))
import numpy as np, scipy.signal as ss, scipy.ndimage as nd
R=16000
def base(y): return y.mean(0)
def mic1(y): return y[0]
def mic2(y): return y[1]

# ---------- hum ----------
def find_lines(x, fmin=40, fmax=4000, prom_db=8.0, presence=0.7, maxlines=16):
    nfft=16384; hop=nfft//2
    f,t,S=ss.stft(x,R,window='hann',nperseg=nfft,noverlap=nfft-hop,boundary=None,padded=False)
    P=np.abs(S)**2+1e-20
    if P.shape[1]<3: return []
    med=np.median(P,1)
    df=f[1]
    w=int(25/df)|1
    local=nd.median_filter(med,size=w,mode='nearest')
    prom=10*np.log10(med/local)
    # per-segment prominence
    locseg=nd.median_filter(P,size=(w,1),mode='nearest')
    pres=(10*np.log10(P/locseg)>prom_db-2).mean(1)
    cand=np.where((f>fmin)&(f<fmax)&(prom>prom_db)&(pres>=presence))[0]
    # local maxima only
    out=[]
    for k in cand:
        if med[k]>=med[k-1] and med[k]>=med[k+1]:
            a,b,c=np.log(med[k-1]),np.log(med[k]),np.log(med[k+1])
            d=0.5*(a-c)/(a-2*b+c)
            out.append(((k+d)*df, prom[k]))
    out.sort(key=lambda z:-z[1])
    return out[:maxlines]
def notch(x, lines, bw=4.0):
    y=x.astype(np.float64)
    for f0,_ in lines:
        b,a=ss.iirnotch(f0, f0/bw, R)
        y=ss.filtfilt(b,a,y)
    return y.astype(np.float32)
def hpf(x, fc=70):
    sos=ss.butter(2,fc,'highpass',fs=R,output='sos')
    return ss.sosfiltfilt(sos,x).astype(np.float32)

# ---------- STFT ----------
N=512; H=128
win=np.sqrt(ss.windows.hann(N,sym=False))  # with hop N/4 needs scaling
def stft(x): return ss.stft(x,R,window='hann',nperseg=N,noverlap=N-H)[2]
def istft(X,n): return ss.istft(X,R,window='hann',nperseg=N,noverlap=N-H)[1][:n].astype(np.float32)

def gcc_delay(X1,X2,maxd=2.5):
    """Per-block dominant TDOA (samples) by GCC-PHAT, parabolic refined, on loud frames."""
    f=np.fft.rfftfreq(N,1/R)
    C=X1*np.conj(X2); C/= np.abs(C)+1e-12
    band=(f>200)&(f<4000)
    taus=np.linspace(-maxd,maxd,51)
    E=np.exp(-2j*np.pi*np.outer(taus,f[band])/R)  # steer
    # score per frame
    sc=np.real(E@C[band])               # (taus, frames)
    return taus, sc
def merge(y, thr_db=9.0, block_s=1.0):
    X1=stft(y[0]); X2=stft(y[1]); n=y.shape[1]
    f=np.fft.rfftfreq(N,1/R)
    P1=np.abs(X1)**2; P2=np.abs(X2)**2
    # gain match by median speech-band level ratio on loud frames
    e=(P1+P2)[(f>300)&(f<3000)].sum(0); loud=e>np.percentile(e,70)
    g=np.sqrt(np.median(P1[(f>300)&(f<3000)][:,loud])/np.median(P2[(f>300)&(f<3000)][:,loud]))
    g=np.clip(g,10**(-3/20),10**(3/20)); X2=X2*g; P2=P2*g*g
    # delay per block: GCC-PHAT summed over loud frames in the block
    taus,sc=gcc_delay(X1,X2)
    fpb=int(block_s*R/H); nb=int(np.ceil(X1.shape[1]/fpb)); d=np.zeros(X1.shape[1])
    glob_w=sc[:,loud].sum(1); dglob=taus[np.argmax(glob_w)]
    for b in range(nb):
        sl=slice(b*fpb,(b+1)*fpb); m=loud[sl]
        if m.sum()<5: d[sl]=dglob; continue
        s=sc[:,sl][:,m].sum(1); d[sl]=taus[np.argmax(s)]
    d=nd.median_filter(d,size=fpb*3+1,mode='nearest')
    # align X2 to X1: X2 lags by d samples -> advance
    X2a=X2*np.exp(2j*np.pi*np.outer(f,d)/R)
    # noise per channel (per bin, 20th percentile of power)
    n1=np.percentile(P1,20,axis=1)[:,None]+1e-20; n2=np.percentile(P2,20,axis=1)[:,None]+1e-20
    w1=1/n1; w2=1/n2
    # per bin-frame outlier: a mic >thr dB louder than the other is rub/wind/touch
    r=10*np.log10((P1+1e-20)/(P2+1e-20))
    k=np.clip((r-thr_db)/6,0,1)   # 0..1 how much mic1 is suspect
    j=np.clip((-r-thr_db)/6,0,1)
    W1=w1*(1-k); W2=w2*(1-j)
    Y=(W1*X1+W2*X2a)/(W1+W2+1e-30)
    return istft(Y,n), d
def merged(y): return merge(y)[0]
def plain_sum_aligned(y): return merge(y,thr_db=1e9)[0]

# ---------- noise reduction ----------
def nr(x, floor_db=-12.0, win_s=4.0, pct=15, over=1.5):
    X=stft(x); P=np.abs(X)**2; T=X.shape[1]
    fps=R/H; blk=int(0.5*fps); half=int(win_s*fps/2)
    Nz=np.zeros_like(P)
    centers=list(range(0,T,blk))
    vals=[np.percentile(P[:,max(0,c-half):c+half+1],pct,axis=1) for c in centers]
    vals=np.array(vals).T  # (F, nc)
    for i in range(P.shape[0]):
        Nz[i]=np.interp(np.arange(T),centers,vals[i])
    Nz*=over/ (pct/50+0.5)  # crude bias comp: percentile under the mean
    gmin=10**(floor_db/20); G=np.ones_like(P); prev=np.zeros(P.shape[0])
    for t in range(T):
        post=P[:,t]/Nz[:,t]
        prio=0.98*prev/Nz[:,t]+0.02*np.maximum(post-1,0)
        g=prio/(1+prio)
        g=np.maximum(g,gmin); G[:,t]=g; prev=(g**2)*P[:,t]
    return istft(X*G,len(x))

# ---------- full chains ----------
def dehum1(x):
    return notch(x, find_lines(x))
def prep_ch(y):
    """hum + HPF per channel (lines found on the mean)"""
    L=find_lines(y.mean(0))
    return np.stack([hpf(notch(c,L)) for c in y])
def base_hum(y): return dehum1(hpf(y.mean(0)))
def m_hum(y): return merge(prep_ch(y))[0]
def m_hum_nr(y): return nr(m_hum(y))
def m_hum_nr6(y): return nr(m_hum(y),floor_db=-6)
def m_hum_nr18(y): return nr(m_hum(y),floor_db=-18)

# ---------- neural ----------
import sherpa_onnx
_den={}
def _neural(kind):
    if kind not in _den:
        mc=sherpa_onnx.OfflineSpeechDenoiserModelConfig(num_threads=4)
        if kind=='gtcrn': mc.gtcrn=sherpa_onnx.OfflineSpeechDenoiserGtcrnModelConfig(model=BENCH+'/models/gtcrn_simple.onnx')
        else: mc.dpdfnet=sherpa_onnx.OfflineSpeechDenoiserDpdfNetModelConfig(model=f'{BENCH}/models/{kind}.onnx')
        _den[kind]=sherpa_onnx.OfflineSpeechDenoiser(sherpa_onnx.OfflineSpeechDenoiserConfig(model=mc))
    return _den[kind]
def neural(x,kind):
    d=_neural(kind)
    # level matters for these models: feed at about -26 dBFS RMS, restore after
    g=10**(-26/20)/(np.sqrt(np.mean(x**2))+1e-9)
    o=d.run(x*g,16000)
    y=np.array(o.samples,dtype=np.float32)
    if o.sample_rate!=16000: y=ss.resample_poly(y,16000,o.sample_rate).astype(np.float32)
    y=np.pad(y,(0,max(0,len(x)-len(y))))[:len(x)]
    return y/g
def m_hum_gtcrn(y): return neural(m_hum(y),'gtcrn')
def m_hum_dpdf(y): return neural(m_hum(y),'dpdfnet_baseline')
def m_hum_dpdf2(y): return neural(m_hum(y),'dpdfnet2')
def base_gtcrn(y): return neural(y.mean(0),'gtcrn')

# ---------- the Rust build ----------
import subprocess, tempfile, soundfile as sf, os
LAKE=os.environ.get('LAKE_BIN',os.path.join(os.path.dirname(os.path.abspath(__file__)),'../../target/release/lake'))
def _rust(y, two_mic=True, env=None):
    d=tempfile.mkdtemp(); f=os.path.join(d,'in.flac'); sf.write(f,y.T,16000)
    e=dict(os.environ); e.update(env or {})
    subprocess.run([LAKE,'--library',d+'/nolib','prep',f,'--two-mic',str(two_mic).lower(),'--out',d],check=True,capture_output=True,env=e)
    x,_=sf.read(os.path.join(d,'in.clean.wav'),dtype='float32'); return x
def rust(y): return _rust(y,True)
def rust_mono(y): return _rust(y,False)
def _mt(y,thr): return nr(merge(prep_ch(y),thr_db=thr)[0])
def thr9(y): return _mt(y,9)
def thr12(y): return _mt(y,12)
def thr15(y): return _mt(y,15)
def thr_inf(y): return _mt(y,1e9)

# ---------- one step at a time (which step earns its place) ----------
def hum_hpf(y): return base_hum(y)                              # hum notches + high-pass on the average
def hum_hpf_nr(y): return nr(base_hum(y))                       # ... + noise reduction, no two-mic merge
def merge_only(y): return m_hum(y)                              # hum, high-pass, two-mic merge, no noise reduction
def merge_norej(y): return merge(prep_ch(y),thr_db=1e9)[0]      # ... merge without the one-mic rejection
def merge_norej_nr(y): return nr(merge_norej(y))
