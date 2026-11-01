const {chromium}=require('playwright');
const fs=require('fs');
const code=`fn main() {
    let items = vec![1, 2, 3];
    for item in items.iter() {
        if *item % 2 == 0 {
            println!("even: {}", item);
        } else {
            // odd numbers are skipped
            continue;
        }
    }
    let total: i32 = items.iter().sum();
    println!("total = {}", total);
}`;
fs.writeFileSync('tests/code.truth.txt',code);
const esc=s=>s.replace(/&/g,'&amp;').replace(/</g,'&lt;');
const lines=code.split('\n').map((l,i)=>`<div class=l><span class=n>${i+1}</span><span class=t>${esc(l)||' '}</span></div>`).join('');
const pages={
code:`<style>body{margin:0;background:#1e1f29;padding:28px}.l{display:flex;font:20px/30px 'JetBrains Mono',monospace;white-space:pre;color:#e6e6e6}.n{width:48px;color:#6b7089;text-align:right;padding-right:22px}</style>${lines}`,
web:`<style>body{margin:0;font:18px/1.5 'Liberation Sans',sans-serif;background:#fff;color:#222;display:flex;width:900px}
aside{width:230px;background:#f2f3f5;padding:24px;line-height:2}aside b{display:block;margin-bottom:8px}main{padding:24px 32px;width:560px}
h1{font-size:30px;margin:0 0 14px}p{margin:0 0 14px}</style>
<aside><b>Navigation</b>Home<br>Settings<br>Plugins<br>About</aside>
<main><h1>Getting Started</h1><p>Press the global hotkey to capture a region of the screen and recognize the text inside it.</p>
<p>You can correct the recognized text before translating it into your target language.</p><h1>Notes</h1><p>Translation results are shown next to the original text.</p></main>`,
table:`<style>body{margin:0;padding:24px;background:#fff;font:19px 'Liberation Sans',sans-serif;color:#222}table{border-collapse:collapse}td,th{border:1px solid #999;padding:10px 22px;text-align:left}th{background:#eef}</style>
<table><tr><th>Name</th><th>Version</th><th>Status</th></tr><tr><td>daemon</td><td>0.1.0</td><td>Running</td></tr><tr><td>worker</td><td>0.1.0</td><td>Idle</td></tr><tr><td>plugin-host</td><td>0.0.3</td><td>Stopped</td></tr></table>`};
(async()=>{const b=await chromium.launch();for(const [k,h] of Object.entries(pages)){
const p=await b.newPage({viewport:{width:k=='web'?900:760,height:400}});await p.setContent(h);
await p.screenshot({path:`tests/${k}.png`,fullPage:true});}
await b.close()})();
