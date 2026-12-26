// node render.cjs <service, e.g. discord> <masked page.html> <out.png> <theme> [width height] [pixels up from the end]
// Draws a masked copy of the service's page with its small.js and a Farder skin, in an invisible Chrome.
const fs=require('fs'),path=require('path'),W=path.resolve(__dirname,'../..');
const {chromium}=require(process.env.PLAYWRIGHT||W+'/scripts/selftest/node_modules/playwright-core');
(async()=>{const [service,page,out,theme,w=420,h=520,up=0]=process.argv.slice(2);
const css=fs.readFileSync(`${W}/client/src/themes/${theme}/theme.css`,'utf8'),rs=fs.readFileSync(`${W}/client/src-tauri/src/web_chats/mod.rs`,'utf8'),look={};
for(const [,k,n,o] of rs.matchAll(/"(\w+)": var\("([\w-]+)", "([^"]+)"\)/g)){const m=css.match(new RegExp('--xp-'+n+':\\s*([^;]+);'));look[k]=m?m[1].trim():o}
const js=fs.readFileSync(`${W}/client/src-tauri/src/web_chats/${service}/small.js`,'utf8').replace('(ARGS)','('+JSON.stringify({on:true,to:null,look})+')');
const b=await chromium.launch({executablePath:'/usr/bin/google-chrome'}),g=await b.newPage({viewport:{width:+w,height:+h}});
await g.route('https://pic.invalid/**',r=>r.fulfill({contentType:'image/svg+xml',body:'<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="'+(r.request().url().includes('/1/')?'#4a8':'#c84')+'"/></svg>'}));await g.goto('file://'+path.resolve(page));console.log(await g.evaluate(js),JSON.stringify(look));
await g.evaluate((up)=>{const s=document.querySelector('main [class*="scroller_"]');s.scrollTop=1e9;s.scrollTop-=up},+up);await g.waitForTimeout(300);await g.screenshot({path:out});await b.close()})()
