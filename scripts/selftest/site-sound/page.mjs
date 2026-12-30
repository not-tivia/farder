import http from "node:http";
// A tone at 2% of full scale; every second a burst at 20%.
http.createServer((q, r) => { r.writeHead(200, { "Content-Type": "text/html" }); r.end(`<title>Discord</title><script>const c=new AudioContext(),o=c.createOscillator(),g=c.createGain();o.frequency.value=300;g.gain.value=0.005;o.connect(g).connect(c.destination);o.start();setInterval(()=>{const t=c.currentTime;g.gain.setValueAtTime(0.05,t);g.gain.setValueAtTime(0.005,t+0.2)},1000)</script>`); }).listen(18391, "127.0.0.1");
