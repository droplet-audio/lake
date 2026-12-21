import os
BENCH=os.environ.get('BENCH',os.path.expanduser('~/.cache/lake-audio-bench'))
"""Droplet-like two-mic scenes. Levels are raw (before the +18 dB sync gain)."""
import numpy as np, soundfile as sf, glob, os, subprocess, scipy.signal as ss, json
import sys
R=16000; rng=np.random.default_rng(int(sys.argv[1]) if len(sys.argv)>1 else 7)
OUT=sys.argv[2] if len(sys.argv)>2 else 'scenes'
def db(x): return 10**(x/20)
def rms(x): return np.sqrt(np.mean(x**2)+1e-20)
def active_rms(x):
    f=x[:len(x)//320*320].reshape(-1,320); e=np.sqrt((f**2).mean(1)); 
    return np.sqrt(np.mean(e[e>0.1*e.max()]**2))
def frac_delay(x,d):
    n=np.arange(-32,33); h=np.sinc(n-d)*np.blackman(65); h/=h.sum()
    return np.convolve(x,h,mode='same')
def rir(rt60=0.4,direct=1.0,drr_lin=1.0):
    n=int(rt60*R); t=np.arange(n)/R
    h=rng.standard_normal(n)*np.exp(-6.9*t/rt60); h[:int(0.003*R)]=0
    h*=np.sqrt(drr_lin)/np.sqrt(np.sum(h**2)); h[0]=direct   # direct-to-reverberant ratio
    return h
def diffuse(n,spec_tilt=-1.0,d=0.0377):
    """Two-channel diffuse noise with sinc coherence; 1/f^(tilt) colouring."""
    nf=512; hop=256
    a=rng.standard_normal(n+nf); b=rng.standard_normal(n+nf)
    f,_,A=ss.stft(a,R,nperseg=nf,noverlap=nf-hop); _,_,B=ss.stft(b,R,nperseg=nf,noverlap=nf-hop)
    rho=np.sinc(2*f*d/343.0)[:,None]
    col=np.maximum(f,50.0)[:,None]**(spec_tilt/2)
    N1=A*col; N2=(rho*A+np.sqrt(1-rho**2)*B)*col
    _,x1=ss.istft(N1,R,nperseg=nf,noverlap=nf-hop); _,x2=ss.istft(N2,R,nperseg=nf,noverlap=nf-hop)
    return np.stack([x1[:n],x2[:n]])
def opus(ch):
    """libopus CELT 40 kbit/s at 16 kHz, as the firmware does, per channel."""
    out=[]
    for i,x in enumerate(ch):
        sf.write(BENCH+'/_o.wav',x.astype(np.float32),R,subtype='FLOAT')
        subprocess.run(['ffmpeg','-v','error','-y','-i',BENCH+'/_o.wav','-c:a','libopus','-b:a','40k','-vbr','off','-application','lowdelay','-frame_duration','20',BENCH+'/_o.opus'],check=True)
        subprocess.run(['ffmpeg','-v','error','-y','-i',BENCH+'/_o.opus','-ar','16000','-f','f32le',BENCH+'/_o.raw'],check=True)
        y=np.fromfile(BENCH+'/_o.raw',dtype=np.float32)
        y=np.pad(y,(0,max(0,len(x)-len(y))))[:len(x)]; out.append(y)
    return np.stack(out)
def load_utts(names):
    xs=[];refs=[]
    for b in names:
        x,_=sf.read(f'utt/{b}.wav',dtype='float32'); xs.append(x); refs.append(open(f'utt/{b}.txt').read().strip())
    return xs,refs
def lay(xs, gap=(0.8,2.5)):
    parts=[np.zeros(int(1.0*R))]
    for x in xs:
        parts.append(x); parts.append(np.zeros(int(rng.uniform(*gap)*R)))
    return np.concatenate(parts)
def hum(n,lines,level):
    t=np.arange(n)/R; y=np.zeros(n)
    for f,rel in lines:
        y+=db(rel)*np.sin(2*np.pi*f*(1+rng.uniform(-2e-4,2e-4))*t+rng.uniform(0,6.28))
    return y/rms(y)*db(level)
ALL=sorted(os.path.basename(f)[:-4] for f in glob.glob('utt/*.wav'))
def wearer(x,level=-48):
    """MIC1 nearer the mouth: MIC2 1.7 samples later and 1.3 dB quieter (audio review)."""
    x=x/active_rms(x)*db(level)
    return np.stack([x, frac_delay(x,1.7)*db(-1.3)])
def far(x,level,delay=0.0,rt=0.4):
    h1=rir(rt); h2=rir(rt)
    a=ss.fftconvolve(x,h1)[:len(x)]; b=frac_delay(ss.fftconvolve(x,h2)[:len(x)],delay)
    g=db(level)/active_rms(a)
    return np.stack([a,b])*g
def floor(n,level=-67):
    d=diffuse(n,-1.0); d=d/rms(d[0])*db(level)
    self_noise=rng.standard_normal((2,n))*db(-88)
    return d+self_noise
def music(n,level):
    xs=[]
    for f in ['Kevin_MacLeod_-_Vibe_Ace','admiralbob77_-_Choice_-_Drum-bass']:
        x,sr=sf.read(f'{BENCH}/corpus/{f}.ogg',dtype='float32'); x=x.mean(1) if x.ndim>1 else x
        xs.append(ss.resample_poly(x,R,sr) if sr!=R else x)
    x=np.concatenate(xs*20)[:n]
    return far(x,level,delay=0.3,rt=0.5)
def babble(n,level,k=6):
    tts=[u for u in ALL if u.startswith('tts')]
    acc=np.zeros((2,n))
    for j in range(k):
        xs,_=load_utts(list(rng.permutation(tts)[:20]))
        x=np.tile(np.concatenate(xs),n//len(np.concatenate(xs))+2)[:n]
        acc+=far(x,0,delay=rng.uniform(-1.5,1.5),rt=0.6)
    return acc/rms(acc[0])*db(level)
def rub(n,level=-32):
    y=np.zeros(n); t=0
    while True:
        t+=int(rng.uniform(3,9)*R)
        if t>=n: break
        L=int(rng.uniform(0.3,1.5)*R); L=min(L,n-t)
        b=ss.lfilter(*ss.butter(2,[40,700],'bandpass',fs=R),rng.standard_normal(L))
        env=np.hanning(L)*(1+0.5*np.sin(np.linspace(0,30,L)))
        y[t:t+L]+=b*env
    y=y/ (rms(y[y!=0]) if np.any(y) else 1)*db(level)
    return np.stack([y, 0.05*y])  # mostly on MIC1 (lapel at the lid port)
SCENES={
 'clean':       dict(src='wearer', hum=None, extra=None, floor=-95),
 'quiet_hum':   dict(src='wearer', hum=[(345,0),(690,-3)], extra=None),
 'quiet_nohum': dict(src='wearer', hum=None, extra=None),
 'partner_hum': dict(src='partner', hum=[(345,0),(690,-3)], extra=None),
 'tv_music':    dict(src='wearer', hum=[(345,0),(690,-3)], extra='music'),
 'cafe':        dict(src='wearer', hum=None, extra='babble'),
 'rub':         dict(src='wearer', hum=[(345,0),(690,-3)], extra='rub'),
 'mains_fan':   dict(src='wearer', hum=[(60,0),(120,-2),(180,-4),(240,-6),(300,-8),(360,-10)], extra='fan'),
}
def build(name, utts):
    s=SCENES[name]; xs,refs=load_utts(utts); x=lay(xs); n=len(x)
    sig = wearer(x) if s['src']=='wearer' else far(x,-60,delay=0.0)
    y=sig+floor(n,s.get('floor',-67))
    if s['hum']: y+=hum(n,s['hum'],-67)
    if s['extra']=='music': y+=music(n,-54)
    if s['extra']=='babble': y+=babble(n,-56)
    if s['extra']=='rub': y+=rub(n)
    if s['extra']=='fan':
        d=diffuse(n,0.0); y+=d/rms(d[0])*db(-58)
    y=opus(y)
    y=np.clip(y*db(18),-1,1)   # sync applies +18 dB and clamps
    return y.astype(np.float32), ' '.join(refs)
if __name__=='__main__':
    os.makedirs(OUT,exist_ok=True)
    only=[s for s in os.environ.get('SCENES','').split(',') if s]
    for name in SCENES:
        if only and name not in only: continue
        if os.path.exists(f'{OUT}/{name}.flac'): continue
        y,ref=build(name, ALL)
        sf.write(f'{OUT}/{name}.flac',y.T,R); open(f'{OUT}/{name}.txt','w').write(ref)
        print(name, len(y[0])/R, 'raw rms dBFS', 20*np.log10(rms(y[0]))-18)
