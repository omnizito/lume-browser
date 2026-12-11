//! Scripts Lume runs inside web pages. They report back through console messages that start
//! with `lume:` and, where a page could forge them, carry a secret token the page never sees.

/// Reports whether this frame plays sound: `lume:audio:<frame id>:<0|1>`.
pub const AUDIO: &str = r#"(()=>{if(window.__lumeAudio)return;const id=Math.random().toString(36).slice(2);window.__lumeAudio=id;let last=false;const report=()=>{const on=[...document.querySelectorAll('video,audio')].some(m=>!m.paused&&!m.ended&&!m.muted&&m.volume>0);if(on!==last){last=on;console.debug('lume:audio:'+id+':'+(on?1:0));}};for(const e of ['play','playing','pause','ended','volumechange','emptied'])document.addEventListener(e,report,true);addEventListener('pagehide',()=>{if(last){last=false;console.debug('lume:audio:'+id+':0');}});report();})()"#;

/// Watches sign-in forms and reports what was typed: `lume:password:<token>:{"u":…,"p":…}`.
pub fn password_capture(token: &str) -> String {
    let token = serde_json::Value::String(token.to_owned());
    format!(
        r#"((token)=>{{if(window.__lumePasswords)return;window.__lumePasswords=1;const plain=f=>['text','email','tel',''].includes(f.type);const send=root=>{{const pw=[...root.querySelectorAll('input[type=password]')].find(i=>i.value);if(!pw)return;const fields=[...(pw.form||root).querySelectorAll('input')];let user='';for(let i=fields.indexOf(pw)-1;i>=0;i--){{if(plain(fields[i])&&fields[i].value){{user=fields[i].value;break;}}}}console.debug('lume:password:'+token+':'+JSON.stringify({{u:user,p:pw.value}}));}};document.addEventListener('submit',e=>send(e.target),true);document.addEventListener('click',e=>{{const b=e.target.closest&&e.target.closest('button,input[type=submit]');if(b)send(b.form||document);}},true);document.addEventListener('keydown',e=>{{if(e.key==='Enter'&&e.target.type==='password')send(e.target.form||document);}},true);}})({token})"#
    )
}

/// Fills a saved sign-in into the page, now or when the form appears.
pub fn password_fill(origin: &str, username: &str, password: &str) -> String {
    let [origin, username, password] =
        [origin, username, password].map(|value| serde_json::Value::String(value.to_owned()));
    format!(
        r#"((origin,u,p)=>{{if(location.origin!==origin)return;const plain=f=>['text','email','tel',''].includes(f.type);const set=(el,v)=>{{Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(el,v);el.dispatchEvent(new Event('input',{{bubbles:true}}));el.dispatchEvent(new Event('change',{{bubbles:true}}));}};const fill=()=>{{const pw=[...document.querySelectorAll('input[type=password]')].find(i=>!i.value&&i.offsetParent!==null);if(!pw)return false;const fields=[...(pw.form||document).querySelectorAll('input')];for(let i=fields.indexOf(pw)-1;i>=0;i--){{const f=fields[i];if(plain(f)&&f.offsetParent!==null){{if(u&&!f.value)set(f,u);break;}}}}set(pw,p);return true;}};if(fill())return;let tries=0;const watch=new MutationObserver(()=>{{if(fill()||++tries>60)watch.disconnect();}});watch.observe(document.documentElement,{{childList:true,subtree:true}});setTimeout(()=>watch.disconnect(),15000);}})({origin},{username},{password})"#
    )
}

/// Shows the main article of the page in a clean layout; running it again restores the page.
pub fn reader(token: &str) -> String {
    let token = serde_json::Value::String(token.to_owned());
    format!(
        r#"((token)=>{{if(document.documentElement.dataset.lumeReader){{location.reload();return;}}const scores=new Map();const add=(e,v)=>{{if(e&&e!==document.body)scores.set(e,(scores.get(e)||0)+v);}};for(const p of document.querySelectorAll('p,pre,blockquote,li')){{const n=p.innerText.trim().length;if(n<40)continue;add(p.parentElement,n);add(p.parentElement&&p.parentElement.parentElement,n/2);}}let best=null,max=0;for(const [e,s] of scores){{const links=[...e.querySelectorAll('a')].reduce((n,a)=>n+a.innerText.length,0);const v=s*(1-links/Math.max(e.innerText.length,1));if(v>max){{max=v;best=e;}}}}if(!best||max<300){{console.debug('lume:notice:'+token+':Lume could not find an article on this page.');return;}}const title=((document.querySelector('h1')||{{}}).innerText||document.title).trim();const body=best.cloneNode(true);body.querySelectorAll('script,style,noscript,iframe,form,button,input,select,textarea,nav,aside,footer,header,svg,canvas,[aria-hidden=true],[hidden]').forEach(e=>e.remove());body.querySelectorAll('*').forEach(e=>{{for(const a of [...e.attributes])if(!['href','src','alt','title','colspan','rowspan'].includes(a.name))e.removeAttribute(a.name);}});body.querySelectorAll('h1').forEach(h=>{{if(h.innerText.trim()===title)h.remove();}});document.documentElement.dataset.lumeReader='1';document.head.innerHTML='<meta charset="utf-8"><meta name="viewport" content="width=device-width"><style>html{{background:#1f2121;color:#e6e7e7}}body{{max-width:44rem;margin:3rem auto;padding:0 1.5rem 4rem;font:19px/1.7 Georgia,"Times New Roman",serif}}h1{{font:600 2.1rem/1.25 system-ui,sans-serif;margin:0 0 .4rem}}.lume-site{{font:14px system-ui,sans-serif;color:#9a9e9e;margin-bottom:2.2rem}}a{{color:#bac3ff}}img,video,figure{{max-width:100%;height:auto}}pre{{overflow:auto;font-size:15px}}h2,h3{{font-family:system-ui,sans-serif;line-height:1.3}}</style>';document.title=title;document.body.replaceChildren();const heading=document.createElement('h1');heading.textContent=title;const site=document.createElement('div');site.className='lume-site';site.textContent=location.hostname+' · Reader mode';document.body.append(heading,site,...body.childNodes);scrollTo(0,0);}})({token})"#
    )
}

/// Puts the playing (or largest) video in a picture-in-picture window, or brings it back.
pub fn picture_in_picture(token: &str) -> String {
    let token = serde_json::Value::String(token.to_owned());
    format!(
        r#"((token)=>{{(async()=>{{try{{if(document.pictureInPictureElement){{await document.exitPictureInPicture();return;}}const videos=[...document.querySelectorAll('video')].filter(v=>v.readyState>0);const video=videos.find(v=>!v.paused)||videos.sort((a,b)=>b.clientWidth*b.clientHeight-a.clientWidth*a.clientHeight)[0];if(!video){{console.debug('lume:notice:'+token+':There is no video on this page.');return;}}video.disablePictureInPicture=false;await video.requestPictureInPicture();}}catch(error){{console.debug('lume:notice:'+token+':Picture in picture is unavailable here: '+error.message);}}}})();}})({token})"#
    )
}
