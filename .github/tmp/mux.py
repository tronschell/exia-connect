import socket,struct,plistlib,threading,time,sys
def log(*a): print(time.strftime('%H:%M:%S'),*a,flush=True)
def send(c,d,t=0): b=plistlib.dumps(d); c.sendall(struct.pack('<IIII',16+len(b),1,8,t)+b)
v4=struct.pack('<HH4s8x',2,0,bytes([127,0,0,1]))+bytes(112)
v6=struct.pack('<HHI16sI',23,0,0,bytes(15)+b'\x01',0)+bytes(100)
n=[0]
def client(c):
    try:
        while True:
            h=c.recv(16)
            if len(h)<16: return
            size,_,_,tag=struct.unpack('<IIII',h); b=b''
            while len(b)<size-16: b+=c.recv(size-16-len(b))
            m=plistlib.loads(b); k=m.get('MessageType'); log('asked',k,m.get('kLibUSBMuxVersion'))
            if k=='ListDevices': send(c,{'DeviceList':[]},tag)
            elif k=='Listen':
                send(c,{'MessageType':'Result','Number':0},tag)
                for a in (v4,v6):
                    time.sleep(6); n[0]+=1
                    send(c,{'MessageType':'Attached','DeviceID':n[0],'Properties':{'ConnectionType':'Network','DeviceID':n[0],'SerialNumber':'FAKE','NetworkAddress':a}}); log('attached',len(a))
            else: send(c,{'MessageType':'Result','Number':3},tag)
    except Exception as e: log('client',repr(e))
def serve(f,a,h):
    s=socket.socket(f); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); s.bind(a); s.listen(9)
    while True: h(*s.accept())
def hit(c,a): log('PHONE DIALED FROM',a[0]); c.close()
for f,a,h in ((socket.AF_INET,('127.0.0.1',62078),hit),(socket.AF_INET6,('::1',62078),hit)): threading.Thread(target=serve,args=(f,a,h),daemon=True).start()
serve(socket.AF_INET,('127.0.0.1',27015),lambda c,a: threading.Thread(target=client,args=(c,),daemon=True).start())
