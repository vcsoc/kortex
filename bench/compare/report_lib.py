import html, re

def esc(s): return html.escape(s,quote=False)
def inline(s):
    s=esc(s)
    s=re.sub(r'`([^`]+)`',r'<code>\1</code>',s)
    s=re.sub(r'\*\*([^*]+)\*\*',r'<strong>\1</strong>',s)
    return s
def md(text):
    out=[];lines=text.split('\n');i=0
    while i<len(lines):
        l=lines[i]
        if l.startswith('# '): i+=1;continue
        m=re.match(r'(#{2,4}) (.*)',l)
        if m: n=len(m.group(1));out.append(f'<h{n}>{inline(m.group(2))}</h{n}>');i+=1;continue
        if l.startswith('|'):
            rows=[]
            while i<len(lines) and lines[i].startswith('|'): rows.append([c.strip() for c in lines[i].strip().strip('|').split('|')]);i+=1
            hdr=rows[0];body=[r for r in rows[2:]]
            t='<div class="tw"><table><thead><tr>'+''.join(f'<th>{inline(c)}</th>' for c in hdr)+'</tr></thead><tbody>'
            for r in body: t+='<tr>'+''.join(f'<td>{inline(c)}</td>' for c in r)+'</tr>'
            out.append(t+'</tbody></table></div>');continue
        if re.match(r'(- |\d+\. )',l):
            tag='ol' if l[0].isdigit() else 'ul';items=[]
            while i<len(lines) and re.match(r'(- |\d+\. )',lines[i]): items.append(re.sub(r'^(- |\d+\. )','',lines[i]));i+=1
            out.append(f'<{tag}>'+''.join(f'<li>{inline(x)}</li>' for x in items)+f'</{tag}>');continue
        if l.strip()=='' : i+=1;continue
        p=[]
        while i<len(lines) and lines[i].strip() and not lines[i].startswith(('|','#','- ')) and not re.match(r'\d+\. ',lines[i]): p.append(lines[i]);i+=1
        out.append('<p>'+inline(' '.join(p))+'</p>')
    return '\n'.join(out)

def chart(title,cats,series,ymax,area=False,unit='',note='',rot=True,ymin=0,height=300):
    w,h=860,height;L,Rm,T,B=52,16,16,70 if rot else 40
    pw,ph=w-L-Rm,h-T-B;n=len(cats)
    pad=60
    x=lambda i:L+pad+((pw-2*pad)*i/(n-1) if n>1 else (pw-2*pad)/2)
    y=lambda v:T+ph-(v-ymin)/(ymax-ymin)*ph
    s=[f'<svg viewBox="0 0 {w} {h}" role="img" aria-label="{esc(title)}">']
    for k in range(6):
        v=ymin+(ymax-ymin)*k/5;yy=y(v)
        s.append(f'<line class="grid" x1="{L}" x2="{w-Rm}" y1="{yy:.1f}" y2="{yy:.1f}"/><text class="ax" x="{L-8}" y="{yy+4:.1f}" text-anchor="end">{v:g}</text>')
    for i,c in enumerate(cats):
        if rot: s.append(f'<text class="ax" transform="translate({x(i):.1f},{h-B+14}) rotate(-35)" text-anchor="end">{esc(c)}</text>')
        else: s.append(f'<text class="ax" x="{x(i):.1f}" y="{h-B+20}" text-anchor="middle">{esc(c)}</text>')
    s.append(f'<line class="axis" x1="{L}" x2="{w-Rm}" y1="{y(ymin):.1f}" y2="{y(ymin):.1f}"/>')
    for name,vals,cls in series:
        pts=[(x(i),y(v)) for i,v in enumerate(vals)]
        d='M'+' L'.join(f'{a:.1f},{b:.1f}' for a,b in pts)
        if area: s.append(f'<path class="area {cls}" d="{d} L{pts[-1][0]:.1f},{y(ymin):.1f} L{pts[0][0]:.1f},{y(ymin):.1f} Z"/>')
        s.append(f'<path class="line {cls}" d="{d}"/>')
        for i,(a,b) in enumerate(pts): s.append(f'<circle class="dot {cls}" cx="{a:.1f}" cy="{b:.1f}" r="3.5"><title>{esc(name)} / {esc(cats[i])}: {vals[i]:g}{unit}</title></circle>')
    s.append('</svg>')
    leg=''.join(f'<span class="lg"><i class="sw {c}"></i>{esc(nm)}</span>' for nm,_,c in series)
    return f'<figure class="card"><figcaption>{esc(title)}</figcaption><div class="legend">{leg}</div>{"".join(s)}{f"<p class=note>{esc(note)}</p>" if note else ""}</figure>'

def cum(sc): 
    t=0;o=[]
    for s,w in zip(sc,W): t+=s*w/5;o.append(round(t,1))
    return o
def tot(sc): return cum(sc)[-1]

CSS="""
:root{--bg:#f6f9fd;--panel:#fff;--text:#1d2a3a;--muted:#5b6b80;--line:#dbe5f1;--accent:#3d7bd9;--k:#3d7bd9;--g:#e09b3d;--k2:#9db9e8;--g2:#f0c98c;--th:#eaf1fb;--code:#eef3fa}
[data-theme=dark]{--bg:#1e2227;--panel:#282d33;--text:#e4e9ef;--muted:#9aa6b4;--line:#3a414a;--accent:#7fa8e0;--k:#7fa8e0;--g:#d9a860;--k2:#4a6a96;--g2:#8a6d3e;--th:#313840;--code:#313840}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:15px/1.6 -apple-system,Segoe UI,Roboto,sans-serif}
header{position:sticky;top:0;z-index:5;background:var(--panel);border-bottom:1px solid var(--line);display:flex;align-items:center;gap:12px;padding:12px 28px}
header h1{font-size:17px;margin:0;flex:1;font-weight:600;word-break:break-all}
.btn{width:38px;height:38px;border-radius:10px;border:1px solid var(--line);background:var(--bg);color:var(--accent);display:grid;place-items:center;cursor:pointer}
.btn:hover{border-color:var(--accent)}.btn svg{width:20px;height:20px;fill:none;stroke:currentColor;stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round}
.sun{display:none}[data-theme=dark] .sun{display:block}[data-theme=dark] .moon{display:none}
main{max-width:980px;margin:0 auto;padding:24px 28px 60px}
h2{margin:36px 0 12px;padding-bottom:6px;border-bottom:2px solid var(--line);font-size:22px}h3{margin:26px 0 8px;font-size:17px;color:var(--accent)}h4{margin:18px 0 6px}
.meta{color:var(--muted);font-size:13px;margin:0 0 6px}
.kpis{display:grid;grid-template-columns:repeat(auto-fit,minmax(190px,1fr));gap:12px;margin:16px 0}
.kpi{background:var(--panel);border:1px solid var(--line);border-radius:12px;padding:14px 16px}.kpi b{display:block;font-size:26px}.kpi span{color:var(--muted);font-size:12px}
.card{background:var(--panel);border:1px solid var(--line);border-radius:12px;padding:14px 16px;margin:16px 0;break-inside:avoid}
figcaption{font-weight:600;margin-bottom:4px}.legend{font-size:13px;color:var(--muted);margin-bottom:4px}.lg{margin-right:16px}
.sw{display:inline-block;width:12px;height:12px;border-radius:3px;margin-right:6px;vertical-align:-1px}
svg{width:100%;height:auto}.grid{stroke:var(--line);stroke-width:1}.axis{stroke:var(--muted)}.ax{fill:var(--muted);font-size:11px}
.line{fill:none;stroke-width:2.4}.line.k,.sw.k,.dot.k{stroke:var(--k);background:var(--k)}.line.g,.sw.g,.dot.g{stroke:var(--g);background:var(--g)}
.line.k2,.sw.k2,.dot.k2{stroke:var(--k2);background:var(--k2)}.line.g2,.sw.g2,.dot.g2{stroke:var(--g2);background:var(--g2)}
.line.k2,.line.g2{stroke-dasharray:6 4}
.dot{stroke:none}.dot.k{fill:var(--k)}.dot.g{fill:var(--g)}.dot.k2{fill:var(--k2)}.dot.g2{fill:var(--g2)}
.area.k{fill:var(--k);opacity:.22}.area.g{fill:var(--g);opacity:.22}.area.k2{fill:var(--k2);opacity:.18}.area.g2{fill:var(--g2);opacity:.18}
.line.k,.line.g,.line.k2,.line.g2{background:none}
.note{color:var(--muted);font-size:12px;margin:4px 0 0}
.tw{overflow-x:auto;margin:12px 0}table{border-collapse:collapse;width:100%;background:var(--panel);font-size:13.5px}
th,td{border:1px solid var(--line);padding:7px 10px;text-align:left;vertical-align:top}th{background:var(--th)}tbody tr:nth-child(even){background:color-mix(in srgb,var(--th) 45%,transparent)}
code{background:var(--code);padding:1px 5px;border-radius:4px;font-size:12.5px}
@media print{
 :root,[data-theme=dark]{--bg:#fff;--panel:#fff;--text:#1d2a3a;--muted:#5b6b80;--line:#dbe5f1;--accent:#3d7bd9;--k:#3d7bd9;--g:#e09b3d;--k2:#9db9e8;--g2:#f0c98c;--th:#eaf1fb;--code:#eef3fa}
 header .btn{display:none}header{position:static;padding:0 0 10px}body{font-size:12px;-webkit-print-color-adjust:exact;print-color-adjust:exact}
 main{max-width:none;padding:0}h2{break-after:avoid}table,figure,.kpi{break-inside:avoid}@page{margin:14mm}}
"""
JS="""
const root=document.documentElement,saved=localStorage.getItem('kc-theme');
root.dataset.theme=saved||(matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light');
document.getElementById('theme').onclick=()=>{const t=root.dataset.theme==='dark'?'light':'dark';root.dataset.theme=t;localStorage.setItem('kc-theme',t)};
const NAME=document.body.dataset.name;
document.getElementById('pdf').onclick=()=>{const old=document.title;document.title=NAME;const p=root.dataset.theme;
 const back=()=>{document.title=old;root.dataset.theme=p;removeEventListener('afterprint',back)};addEventListener('afterprint',back);print()};
"""
ICONS="""<button class="btn" id="theme" title="Toggle light/dark theme" aria-label="Toggle theme"><svg class="moon" viewBox="0 0 24 24"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg><svg class="sun" viewBox="0 0 24 24"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg></button>
<button class="btn" id="pdf" title="Export to PDF" aria-label="Export to PDF"><svg viewBox="0 0 24 24"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/><path d="M8 15h1.5a1.2 1.2 0 0 0 0-2.4H8V18M13 12.6V18h1a2.7 2.7 0 0 0 0-5.4zM18 12.6h-2.2V18M15.8 15.3H18"/></svg></button>"""

