// The pricing card: the stall's calculator, in the game page rather than a second
// window, wearing the trainer card's dark face. The arithmetic lives in math.js and
// the numbers in data.json; this is the panel around them.
(function () {
  if (window.__pcz || !window.__pczData || !window.PCZ_MATH) return;
  window.__pcz = 1;

  var D = window.__pczData, M = window.PCZ_MATH;
  var SPECIES = [], byName = {}, byId = {};
  D.species.forEach(function (s, i) {
    var sp = { id: i + 1, name: s[0], rate: s[1], role: M.ROLES[s[2]] || '', legend: !!s[3] };
    SPECIES.push(sp);
    byName[sp.name.toLowerCase()] = sp;
    byId[sp.id] = sp;
  });
  var ITEMS = D.items.map(function (it) { return { id: it[0], name: it[1], price: it[2], pocket: it[3] }; });

  var css = document.createElement('style');
  css.textContent = `
#pcz{position:fixed;left:0;top:0;z-index:2147483000;width:470px;max-width:calc(100vw - 24px);
  padding:3px;border-radius:16px;background:linear-gradient(to top right,rgba(98,109,180,.3),#2b3147,#3d4463);
  box-shadow:0 25px 50px -12px rgba(8,11,20,.75),0 0 0 1px rgba(98,109,180,.2);
  font-family:system-ui,'Segoe UI',Roboto,sans-serif;color:#e5e9f5;text-shadow:none;display:none}
#pcz *{box-sizing:border-box}
#pcz .shell{position:relative;border-radius:13px;overflow:hidden;padding:14px;
  background:#232738;border:2px solid rgba(98,109,180,.5);max-height:calc(100vh - 30px);
  display:flex;flex-direction:column}
#pcz .shell::before{content:'';position:absolute;inset:0;pointer-events:none;
  background:radial-gradient(circle,rgba(43,49,71,.8),#181b28)}
#pcz .dots{position:absolute;inset:0;pointer-events:none;opacity:.25;
  background-image:radial-gradient(rgba(255,255,255,.15) 1px,transparent 1px);background-size:4px 4px}
#pcz .content{position:relative;z-index:2;display:flex;flex-direction:column;min-height:0}

#pcz .hd{display:flex;align-items:center;gap:8px;padding-bottom:7px;border-bottom:1px solid #3d4463;cursor:grab}
#pcz .hd:active{cursor:grabbing}
#pcz .dia{flex:none;width:14px;height:14px;border-radius:3px;background:#f59e0b;transform:rotate(45deg);
  display:grid;place-items:center;box-shadow:0 0 10px rgba(245,158,11,.45)}
#pcz .dia i{width:6px;height:6px;border-radius:99px;background:#0f172a;display:block}
#pcz .ttl{margin:0;font-size:12px;font-weight:800;letter-spacing:.08em;text-transform:uppercase;
  color:#f1f5f9;white-space:nowrap}
#pcz .chip{font:400 8.5px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.06em;
  text-transform:uppercase;padding:2px 6px;border-radius:4px;background:rgba(255,255,255,.1);
  color:#c7cfe2;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#pcz .tabs{display:flex;align-items:center;margin-left:auto;padding:2px;border-radius:8px;
  background:rgba(21,24,36,.9);border:1px solid #3d4463}
#pcz .tabs button{padding:4px 9px;border-radius:5px;border:0;background:none;color:#94a3b8;
  font:600 9.5px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.05em;
  text-transform:uppercase;cursor:pointer;white-space:nowrap;text-shadow:none}
#pcz .tabs button.on{background:#626db4;color:#fff;font-weight:700}
#pcz .x{flex:none;width:18px;height:18px;margin-left:2px;border-radius:4px;border:1px solid rgba(255,255,255,.16);
  background:rgba(0,0,0,.35);color:rgba(255,255,255,.8);font:700 11px/1 system-ui;cursor:pointer;
  display:grid;place-items:center;padding:0;text-shadow:none}
#pcz .x:hover{background:rgba(0,0,0,.55);color:#fff}

#pcz .body{overflow:auto;padding-right:3px;min-height:0}
#pcz .body::-webkit-scrollbar{width:6px}
#pcz .body::-webkit-scrollbar-thumb{background:rgba(255,255,255,.18);border-radius:99px}

#pcz .sechead{display:flex;align-items:center;justify-content:space-between;gap:6px;margin:9px 0 4px}
#pcz .sechead .lbl{margin:0}
#pcz .boxbtn{height:17px;padding:0 6px;border-radius:4px;border:1px solid #3d4463;
  background:rgba(21,24,36,.9);color:#c7cfe2;font:600 8px ui-monospace,SFMono-Regular,Menlo,monospace;
  letter-spacing:.1em;text-transform:uppercase;cursor:pointer;text-shadow:none}
#pcz .boxbtn:hover{border-color:#f59e0b;color:#f59e0b}
#pcz .picks{display:grid;grid-template-columns:repeat(6,1fr);gap:4px;margin:0 0 8px}
#pcz .picks:empty{display:none}
#pcz .pick{height:36px;min-width:0;border-radius:8px;border:1px solid #3d4463;background:rgba(21,24,36,.8);
  color:#e5e9f5;cursor:pointer;display:flex;flex-direction:column;align-items:center;justify-content:center;
  gap:1px;padding:0 2px;font:inherit;text-shadow:none}
#pcz .pick b{font:700 7.5px ui-monospace,SFMono-Regular,Menlo,monospace;white-space:nowrap;
  overflow:hidden;text-overflow:ellipsis;max-width:100%}
#pcz .pick small{font:600 6.5px ui-monospace,SFMono-Regular,Menlo,monospace;color:rgba(226,232,244,.42)}
#pcz .pick:hover{border-color:rgba(98,109,180,.7)}
#pcz .pick.on{background:#626db4;border-color:rgba(255,255,255,.45);color:#fff}
#pcz .pick.on small{color:rgba(255,255,255,.75)}

#pcz .lbl{display:block;font:600 8px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.13em;
  text-transform:uppercase;color:rgba(226,232,244,.62);margin-bottom:3px}
#pcz input,#pcz select{width:100%;height:29px;border-radius:7px;border:1px solid #3d4463;
  background:rgba(21,24,36,.9);color:#e5e9f5;font:700 11.5px ui-monospace,SFMono-Regular,Menlo,monospace;
  padding:0 8px;outline:none;text-shadow:none}
#pcz input:focus,#pcz select:focus{border-color:#f59e0b;box-shadow:0 0 0 2px rgba(245,158,11,.2)}
#pcz select option{color:#151824}
#pcz input[type=checkbox]{width:13px;height:13px;accent-color:#f59e0b;padding:0;vertical-align:-2px}

#pcz .grades{display:grid;grid-template-columns:repeat(6,1fr);gap:4px}
#pcz .grade{height:29px;border-radius:6px;border:1px solid #3d4463;background:rgba(21,24,36,.9);
  color:#e5e9f5;font:800 13px ui-monospace,SFMono-Regular,Menlo,monospace;cursor:pointer;text-shadow:none;
  transition:background .12s,border-color .12s}
#pcz .grade:hover{border-color:#f59e0b}
#pcz .grade[data-g="6"]{background:#f59e0b;color:#26190a;border-color:#f59e0b;box-shadow:0 0 10px rgba(245,158,11,.3)}
#pcz .grade[data-g="5"]{background:rgba(245,158,11,.28);border-color:rgba(245,158,11,.65)}
#pcz .grade[data-g="4"]{background:rgba(226,232,244,.16);border-color:rgba(226,232,244,.4)}
#pcz .grade[data-g="0"],#pcz .grade[data-g="1"]{color:rgba(226,232,244,.42)}
#pcz .grade[data-g="2"]{color:rgba(226,232,244,.62)}

#pcz .pot{display:flex;align-items:center;gap:7px;margin:6px 0 8px;
  font:600 8.5px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.11em;
  text-transform:uppercase;color:rgba(226,232,244,.62)}
#pcz .pot b{font-size:11px;color:#fff;letter-spacing:0}
#pcz .bar{flex:1;height:8px;border-radius:99px;background:rgba(0,0,0,.4);border:1px solid #3d4463;padding:1px}
#pcz .bar i{display:block;height:100%;border-radius:99px;background:linear-gradient(to right,#34d399,#67e8f9);
  transition:width .15s}

#pcz .two{display:grid;grid-template-columns:1fr 96px;gap:7px}
#pcz .row{display:flex;align-items:center;gap:10px;margin-top:7px;
  font:600 9.5px ui-monospace,SFMono-Regular,Menlo,monospace;color:rgba(226,232,244,.62)}
#pcz .row .lvl{margin-left:auto;display:flex;align-items:center;gap:5px}
#pcz .row .lvl input{width:52px;height:25px;text-align:center;padding:0}

#pcz .offers{display:grid;grid-template-columns:1fr 1fr;gap:6px;margin-top:8px}
#pcz .offer{background:rgba(21,24,36,.85);border:1px solid #3d4463;border-radius:8px;padding:6px 8px;
  display:flex;flex-direction:column;gap:1px;text-align:left;color:#e5e9f5;cursor:pointer;font:inherit;
  text-shadow:none;transition:border-color .12s}
#pcz .offer:hover{border-color:rgba(245,158,11,.6)}
#pcz .offer span{font:600 7.5px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.13em;
  text-transform:uppercase;color:rgba(226,232,244,.62)}
#pcz .offer b{font:800 14px ui-monospace,SFMono-Regular,Menlo,monospace;color:#fff}
#pcz .offer.no{cursor:default}
#pcz .offer.no b{font:600 9.5px ui-monospace,SFMono-Regular,Menlo,monospace;
  color:rgba(226,232,244,.42);letter-spacing:.06em;text-transform:uppercase;padding:3px 0}

#pcz .ask{margin-top:8px;padding-top:8px;border-top:1px solid #3d4463}
#pcz .askrow{display:grid;grid-template-columns:1fr auto;gap:6px;align-items:end}
#pcz .big{display:flex;align-items:center;gap:5px;background:rgba(0,0,0,.4);
  border:1px solid rgba(245,158,11,.55);border-radius:9px;padding:4px 9px}
#pcz .big .cur{font:800 15px ui-monospace,SFMono-Regular,Menlo,monospace;color:#f59e0b}
#pcz .big input{border:0;background:transparent;height:31px;
  font:800 21px ui-monospace,SFMono-Regular,Menlo,monospace;color:#fff;padding:0}
#pcz .big input:focus{box-shadow:none}
#pcz .pass{height:37px;border-radius:9px;border:1px solid #3d4463;background:rgba(21,24,36,.9);
  color:#e5e9f5;font:700 8.5px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.09em;
  text-transform:uppercase;padding:0 9px;cursor:pointer;white-space:nowrap;text-shadow:none}
#pcz .pass:hover{border-color:#f59e0b;color:#f59e0b}

#pcz .taxline{display:flex;align-items:center;gap:8px;margin-top:7px;
  font:600 9px ui-monospace,SFMono-Regular,Menlo,monospace;color:rgba(226,232,244,.62)}
#pcz .taxline label{display:flex;align-items:center;gap:4px}
#pcz .taxline input{width:42px;height:23px;text-align:center;padding:0}
#pcz .taxline .tax{color:#fca5a5}
#pcz .taxline .net{margin-left:auto;color:#4ade80;font-weight:800;letter-spacing:0}
#pcz .note{min-height:12px;margin-top:6px;
  font:600 8px/1.35 ui-monospace,SFMono-Regular,Menlo,monospace;color:rgba(226,232,244,.42)}

#pcz .foot{display:flex;align-items:center;gap:8px;margin-top:9px;padding-top:8px;
  border-top:1px solid #3d4463;font:400 8.5px ui-monospace,SFMono-Regular,Menlo,monospace;
  color:rgba(226,232,244,.62);flex:none}
#pcz .flip{margin-left:auto;height:20px;border-radius:4px;border:1px solid rgba(255,255,255,.16);
  background:rgba(0,0,0,.35);color:rgba(255,255,255,.8);padding:0 7px;
  font:600 8px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.12em;text-transform:uppercase;
  cursor:pointer;text-shadow:none}
#pcz .flip:hover{background:rgba(0,0,0,.55);border-color:rgba(255,255,255,.3);color:#fff}

#pcz .refs{display:grid;grid-template-columns:1fr 1fr;gap:6px;margin-top:7px}
#pcz .ref{background:rgba(21,24,36,.85);border:1px solid #3d4463;border-radius:8px;padding:5px 8px}
#pcz .ref span{display:block;font:600 7.5px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.12em;
  text-transform:uppercase;color:rgba(226,232,244,.62)}
#pcz .ref b{font:800 12.5px ui-monospace,SFMono-Regular,Menlo,monospace;color:#fff}
#pcz .mart{font:600 8.5px ui-monospace,SFMono-Regular,Menlo,monospace;
  color:rgba(226,232,244,.62);margin-top:6px}
#pcz .mart b{color:#f59e0b}

#pcz .sec{margin-top:9px}
#pcz .sec h3{margin:0 0 5px;font:700 8px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.15em;
  text-transform:uppercase;color:#f59e0b}
#pcz .g3{display:grid;grid-template-columns:repeat(3,1fr);gap:5px 7px}
#pcz .g4{display:grid;grid-template-columns:repeat(4,1fr);gap:5px 7px}
#pcz .g3 .lbl,#pcz .g4 .lbl{font-size:6.8px;letter-spacing:.08em;margin-bottom:2px}
#pcz .g3 input,#pcz .g4 input{height:23px;font-size:10px;padding:0 5px;border-radius:5px}
#pcz .bands{display:grid;grid-template-columns:repeat(5,1fr);gap:4px;margin-top:5px}
#pcz .band{background:rgba(21,24,36,.85);border:1px solid #3d4463;border-radius:6px;padding:4px;text-align:center}
#pcz .band small{display:block;font:600 6.5px ui-monospace,SFMono-Regular,Menlo,monospace;
  color:rgba(226,232,244,.42)}
#pcz .band b{font:700 10px ui-monospace,SFMono-Regular,Menlo,monospace;color:#fff}
#pcz .tiny{font:600 7.5px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace;
  color:rgba(226,232,244,.42);margin-top:6px}
#pcz .reset{height:22px;border-radius:5px;border:1px solid #3d4463;background:transparent;
  color:rgba(226,232,244,.62);font:600 8px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.1em;
  text-transform:uppercase;padding:0 8px;cursor:pointer;margin-top:7px;text-shadow:none}
#pcz .reset:hover{border-color:#f59e0b;color:#f59e0b}

#pcz .modal{position:absolute;inset:0;z-index:6;display:flex;padding:8px;
  background:rgba(9,11,18,.74);backdrop-filter:blur(2px)}
#pcz .modal[hidden]{display:none}
#pcz .sheet{flex:1;min-width:0;display:flex;flex-direction:column;border-radius:10px;padding:9px;
  border:1px solid rgba(98,109,180,.55);background:#1b1f2e;box-shadow:0 18px 40px -12px #000}
#pcz .mh{display:flex;align-items:center;gap:6px;padding-bottom:6px;border-bottom:1px solid #3d4463}
#pcz .mh h3{margin:0;font:800 10px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.1em;
  text-transform:uppercase;color:#f1f5f9;white-space:nowrap}
#pcz .mh .x{margin-left:auto}
#pcz .mfind{margin-top:7px;height:26px;font-size:10px}
#pcz .grid{display:grid;grid-template-columns:repeat(4,1fr);gap:4px;margin-top:7px;overflow:auto;
  padding-right:2px;flex:1;min-height:0;align-content:start}
#pcz .grid::-webkit-scrollbar{width:6px}
#pcz .grid::-webkit-scrollbar-thumb{background:rgba(255,255,255,.18);border-radius:99px}
#pcz .bcard{min-width:0;height:43px;border-radius:7px;border:1px solid #3d4463;
  background:rgba(21,24,36,.9);color:#e5e9f5;cursor:pointer;padding:3px 5px;text-align:left;
  display:flex;flex-direction:column;justify-content:center;gap:1px;font:inherit;text-shadow:none}
#pcz .bcard b{font:700 8.5px ui-monospace,SFMono-Regular,Menlo,monospace;white-space:nowrap;
  overflow:hidden;text-overflow:ellipsis}
#pcz .bcard small{font:600 6.5px ui-monospace,SFMono-Regular,Menlo,monospace;
  color:rgba(226,232,244,.45);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#pcz .bcard:hover{border-color:rgba(245,158,11,.7)}
#pcz .bcard.on{border-color:#f59e0b;background:rgba(245,158,11,.16)}
#pcz .bcard.on small{color:rgba(245,158,11,.85)}
#pcz .none{grid-column:1/-1;padding:14px 8px;text-align:center;
  font:600 8.5px ui-monospace,SFMono-Regular,Menlo,monospace;color:rgba(226,232,244,.42)}

/* the item list: a native select's menu is drawn by the browser and cannot be styled,
   so the card owns this one. Fixed, placed from its field, flipped up near the bottom. */
#pcz .pickwrap{position:relative}
#pcz .field{display:flex;align-items:center;gap:6px;width:100%;height:29px;border-radius:7px;
  border:1px solid #3d4463;background:rgba(21,24,36,.9);color:#e5e9f5;padding:0 8px;cursor:pointer;
  font:700 11.5px ui-monospace,SFMono-Regular,Menlo,monospace;text-align:left;text-shadow:none}
#pcz .field:hover{border-color:#4a5480}
#pcz .field.open{border-color:#f59e0b;box-shadow:0 0 0 2px rgba(245,158,11,.2)}
#pcz .field .nm{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#pcz .field .pr{flex:none;font:600 9px ui-monospace,SFMono-Regular,Menlo,monospace;color:rgba(226,232,244,.45)}
#pcz .field .chev{flex:none;width:5px;height:5px;margin:-3px 2px 0 0;border-right:1.5px solid #94a3b8;
  border-bottom:1.5px solid #94a3b8;transform:rotate(45deg);transition:transform .12s}
#pcz .field.open .chev{transform:rotate(-135deg);margin-top:2px;border-color:#f59e0b}

#pcz .menu{position:fixed;z-index:2147483001;border-radius:9px;border:1px solid #4a5480;
  background:#1b1f2e;box-shadow:0 20px 44px -14px #000,0 0 0 1px rgba(98,109,180,.25);overflow:hidden}
#pcz .menu[hidden]{display:none}
#pcz .mfind{display:block;width:100%;height:28px;border:0;border-bottom:1px solid #3d4463;
  background:rgba(0,0,0,.25);color:#e5e9f5;padding:0 9px;border-radius:0;
  font:600 10px ui-monospace,SFMono-Regular,Menlo,monospace;outline:none;text-shadow:none}
#pcz .mfind::placeholder{color:rgba(226,232,244,.35)}
#pcz .mlist{max-height:206px;overflow:auto;padding:4px}
#pcz .mlist::-webkit-scrollbar{width:6px}
#pcz .mlist::-webkit-scrollbar-thumb{background:rgba(255,255,255,.18);border-radius:99px}
#pcz .grp{position:sticky;top:0;z-index:1;padding:5px 6px 3px;background:#1b1f2e;
  font:700 6.5px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.16em;
  text-transform:uppercase;color:rgba(226,232,244,.4)}
#pcz .opt{display:flex;align-items:center;gap:6px;height:22px;padding:0 6px;border-radius:5px;
  cursor:pointer;font:600 10px ui-monospace,SFMono-Regular,Menlo,monospace;color:#cfd7e8}
#pcz .opt .nm{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#pcz .opt .pr{flex:none;font-weight:600;color:rgba(226,232,244,.4)}
#pcz .opt .dot{flex:none;width:4px;height:4px;border-radius:99px;background:transparent}
#pcz .opt.cursor{background:rgba(98,109,180,.3);color:#fff}
#pcz .opt.cursor .pr{color:rgba(255,255,255,.75)}
#pcz .opt.on{color:#f59e0b}
#pcz .opt.on .pr{color:rgba(245,158,11,.7)}
#pcz .opt.on .dot{background:#f59e0b}
#pcz .mfoot{padding:4px 8px 5px;border-top:1px solid #3d4463;
  font:600 6.5px ui-monospace,SFMono-Regular,Menlo,monospace;letter-spacing:.08em;
  color:rgba(226,232,244,.32);text-transform:uppercase}
#pcz .mfoot b{color:rgba(226,232,244,.55);font-weight:700}
#pcz .mempty{padding:12px 6px;text-align:center;
  font:600 8px ui-monospace,SFMono-Regular,Menlo,monospace;color:rgba(226,232,244,.42)}
`;
  document.head.appendChild(css);

  var R = JSON.parse(JSON.stringify(M.DEFAULTS));
  var state = {
    species: 147, grades: [4, 4, 3, 3, 2, 2], nature: 6, shiny: false, tier: 0, level: 22,
    ask: 0, askTouched: false, tax: 0, mode: 'mon', item: 'pokeBall', qty: 1, askItem: 100, view: 'calc'
  };

  var el = document.createElement('div');
  el.id = 'pcz';
  el.innerHTML = `
<div class="shell"><div class="dots"></div><div class="content">
  <div class="hd" id="pcz-hd">
    <span class="dia"><i></i></span>
    <h2 class="ttl" id="pcz-ttl">Pricing Card</h2>
    <span class="chip" id="pcz-chip">Stall</span>
    <span class="tabs" id="pcz-modes">
      <button type="button" data-mode="mon" class="on">Pokémon</button>
      <button type="button" data-mode="item">Items</button>
    </span>
    <button type="button" class="x" id="pcz-x" title="Close (F7)">&times;</button>
  </div>

  <div class="body" id="pcz-body">
    <div id="pcz-calc">
      <div id="pcz-mon">
        <div class="sechead">
          <span class="lbl" id="pcz-partylbl">Your party</span>
          <button type="button" class="boxbtn" id="pcz-boxbtn">Box · 0</button>
        </div>
        <div class="picks" id="pcz-picks"></div>
        <div>
          <label class="lbl" for="pcz-species">Species</label>
          <input id="pcz-species" list="pcz-dex" placeholder="Type a species" spellcheck="false" autocomplete="off">
          <datalist id="pcz-dex"></datalist>
        </div>
        <div style="margin-top:7px">
          <label class="lbl">Grades <span id="pcz-sum" style="color:rgba(226,232,244,.42)"></span></label>
          <div class="grades" id="pcz-grades"></div>
        </div>
        <div class="pot">
          <span>Potential</span><b id="pcz-pot">0.5</b>
          <span class="bar"><i id="pcz-bar" style="width:50%"></i></span>
          <span id="pcz-fit">temper off</span>
        </div>
        <div class="two">
          <div>
            <label class="lbl" for="pcz-nature">Temper</label>
            <select id="pcz-nature"></select>
          </div>
          <div>
            <label class="lbl" for="pcz-tier">Tier</label>
            <select id="pcz-tier">
              <option value="0">Ordinary</option>
              <option value="1">Strong</option>
              <option value="2">Titan</option>
            </select>
          </div>
        </div>
        <div class="row">
          <label>Shiny <input type="checkbox" id="pcz-shiny"></label>
          <span class="lvl">Lv <input type="number" id="pcz-level" min="1" max="100"></span>
        </div>
        <div class="offers">
          <button type="button" class="offer" id="pcz-ryoma"><span>Ryoma pays</span><b>—</b></button>
          <button type="button" class="offer" id="pcz-oak"><span>Oak pays</span><b>—</b></button>
        </div>
        <div class="ask">
          <div class="askrow">
            <div>
              <label class="lbl" for="pcz-ask">Your ask</label>
              <div class="big"><span class="cur">₽</span><input type="number" id="pcz-ask" min="1"></div>
            </div>
            <button type="button" class="pass" id="pcz-pass" title="Raise the ask so the tax comes out of the buyer">Pass the tax</button>
          </div>
          <div class="taxline">
            <label>Tax <input type="number" id="pcz-tax" min="0" max="20" step="1">%</label>
            <span class="tax" id="pcz-levy">-₽0</span>
            <span class="net" id="pcz-net">You keep ₽0</span>
          </div>
          <div class="note" id="pcz-note"></div>
        </div>
      </div>

      <div id="pcz-item" hidden>
        <div class="two" style="margin-top:9px">
          <div class="pickwrap">
            <label class="lbl">Item</label>
            <button type="button" class="field" id="pcz-itemfield" title="Pick an item">
              <span class="nm" id="pcz-itemname">Potion</span>
              <span class="pr" id="pcz-itemprice">₽300</span>
              <i class="chev"></i>
            </button>
            <div class="menu" id="pcz-itemmenu" hidden>
              <input class="mfind" id="pcz-itemfind" placeholder="Find an item" spellcheck="false" autocomplete="off">
              <div class="mlist" id="pcz-itemlist"></div>
              <div class="mfoot"><b>↑↓</b> move · <b>enter</b> pick · <b>esc</b> close</div>
            </div>
          </div>
          <div>
            <label class="lbl" for="pcz-qty">How many</label>
            <input type="number" id="pcz-qty" min="1" max="999" value="1">
          </div>
        </div>
        <div class="refs">
          <div class="ref"><span>Mart sells</span><b id="pcz-sell">₽0</b></div>
          <div class="ref"><span>Mart buys back</span><b id="pcz-buy">₽0</b></div>
        </div>
        <div class="ask">
          <div class="askrow">
            <div>
              <label class="lbl" for="pcz-askitem">Your ask, each</label>
              <div class="big"><span class="cur">₽</span><input type="number" id="pcz-askitem" min="1"></div>
            </div>
            <button type="button" class="pass" id="pcz-mart" title="Start from the Mart price">Mart price</button>
          </div>
          <div class="taxline">
            <label>Tax <input type="number" id="pcz-taxitem" min="0" max="20" step="1">%</label>
            <span class="tax" id="pcz-levyitem">-₽0</span>
            <span class="net" id="pcz-netitem">You keep ₽0</span>
          </div>
          <div class="mart" id="pcz-itemnote"></div>
        </div>
      </div>
    </div>

    <div id="pcz-rates" hidden>
      <div class="sec">
        <h3>Base prices</h3>
        <div class="g3">
          <div><label class="lbl">Dratini</label><input data-k="d147" type="number"></div>
          <div><label class="lbl">Dragonair</label><input data-k="d148" type="number"></div>
          <div><label class="lbl">Dragonite</label><input data-k="d149" type="number"></div>
          <div><label class="lbl">Shiny, other</label><input data-k="otherShiny" type="number"></div>
          <div><label class="lbl">Titan, other</label><input data-k="otherTitan" type="number"></div>
          <div><label class="lbl">Round to</label><input data-k="round" type="number"></div>
        </div>
      </div>
      <div class="sec">
        <h3>Appraisal</h3>
        <div class="g4">
          <div><label class="lbl">At 0 pot.</label><input data-k="low" type="number" step="0.1"></div>
          <div><label class="lbl">At 1 pot.</label><input data-k="high" type="number" step="0.1"></div>
          <div><label class="lbl">Temper fits</label><input data-k="suits" type="number" step="0.1"></div>
          <div><label class="lbl">Shiny</label><input data-k="shiny" type="number" step="0.1"></div>
          <div><label class="lbl">Tier 0</label><input data-k="tier0" type="number" step="0.05"></div>
          <div><label class="lbl">Tier 1</label><input data-k="tier1" type="number" step="0.05"></div>
          <div><label class="lbl">Tier 2</label><input data-k="tier2" type="number" step="0.05"></div>
        </div>
      </div>
      <div class="sec">
        <h3>Professor Oak</h3>
        <div class="bands" id="pcz-bands"></div>
        <div class="g4" style="margin-top:6px">
          <div><label class="lbl">Pot. +</label><input data-k="oakPotential" type="number" step="0.05"></div>
          <div><label class="lbl">Per level</label><input data-k="oakLevel" type="number" step="0.001"></div>
          <div><label class="lbl">Shiny</label><input data-k="oakShiny" type="number" step="0.1"></div>
          <div><label class="lbl">Round to</label><input data-k="oakRound" type="number"></div>
        </div>
      </div>
      <div class="sec">
        <h3>When you list it</h3>
        <div class="g3">
          <div><label class="lbl">Mon base</label><input data-k="listBase" type="number"></div>
          <div><label class="lbl">Per level</label><input data-k="listLevel" type="number"></div>
          <div><label class="lbl">Item fallback</label><input data-k="itemFallback" type="number"></div>
        </div>
      </div>
      <div class="tiny">The five Oak bands are the game's own and fixed: 190+ pays 50, 120+ pays 100, 60+ pays 200, 30+ pays 350, and anything rarer pays 600. Everything else above is a knob; reset puts them all back.</div>
      <button type="button" class="reset" id="pcz-reset">Reset to the game's numbers</button>
    </div>
  </div>

  <div class="foot">
    <span id="pcz-foot">The tax comes off each sale</span>
    <button type="button" class="flip" id="pcz-view">Rates</button>
  </div>
</div>

<div class="modal" id="pcz-box" hidden>
  <div class="sheet">
    <div class="mh">
      <span class="dia"><i></i></span>
      <h3>The Box</h3>
      <span class="chip" id="pcz-boxn">0</span>
      <button type="button" class="x" id="pcz-boxx" title="Close">&times;</button>
    </div>
    <input id="pcz-boxfind" class="mfind" placeholder="Find a species" spellcheck="false" autocomplete="off">
    <div class="grid" id="pcz-boxgrid"></div>
  </div>
</div>`;
  document.body.appendChild(el);

  var $ = function (id) { return document.getElementById('pcz-' + id); };
  var money = function (n) { return '₽' + Math.round(n).toLocaleString('en-US'); };

  // Where it was left, so it does not jump back on every reload.
  var KEY = 'pcz-pos';
  function place(x, y) {
    var maxX = Math.max(0, window.innerWidth - el.offsetWidth - 8);
    var maxY = Math.max(0, window.innerHeight - 60);
    el.style.left = Math.min(Math.max(0, x), maxX) + 'px';
    el.style.top = Math.min(Math.max(0, y), maxY) + 'px';
  }
  var saved = null;
  try { saved = JSON.parse(localStorage.getItem(KEY) || 'null'); } catch (e) {}
  place(saved ? saved.x : window.innerWidth - 500, saved ? saved.y : 80);

  var shown = false;
  function setShown(on) {
    shown = !!on;
    el.style.display = shown ? 'block' : 'none';
    if (!shown) itemMenuShown(false);
    if (shown) paint();
  }
  window.__pczSet = setShown;
  window.__pczToggle = function () { setShown(!shown); };

  // F7 is the card's own key, read in the page like the dial's F10, so it stays quiet
  // while the player is typing in chat.
  window.addEventListener('keydown', function (e) {
    var t = e.target;
    if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable)) return;
    if (e.code !== 'F7' || e.shiftKey || e.ctrlKey || e.altKey || e.metaKey) return;
    e.preventDefault();
    if (shown && !$('box').hidden) { $('box').hidden = true; return; }
    setShown(!shown);
  }, true);

  // Drag by the header, so the fields and buttons stay clicks.
  var drag = null;
  $('hd').addEventListener('mousedown', function (e) {
    if (e.target.closest('button')) return;
    drag = { x: e.clientX - el.offsetLeft, y: e.clientY - el.offsetTop };
    e.preventDefault();
  });
  window.addEventListener('mousemove', function (e) {
    if (drag) place(e.clientX - drag.x, e.clientY - drag.y);
  });
  window.addEventListener('mouseup', function () {
    if (!drag) return;
    drag = null;
    try { localStorage.setItem(KEY, JSON.stringify({ x: el.offsetLeft, y: el.offsetTop })); } catch (e) {}
  });

  // Your own party and box, handed over by the scanner when the save goes past it.
  // The party keeps its order; the box is the PC's, and the sheet sorts it best first.
  var party = [], box = [];
  function ours(list) {
    return (list || []).filter(function (m) { return m && typeof m.national === 'number' && byId[m.national]; });
  }
  window.__pczSave = function (p, b) {
    party = ours(p).slice(0, 6);
    box = ours(b);
    $('boxbtn').textContent = 'Box \u00b7 ' + box.length;
    $('partylbl').textContent = party.length ? 'Your party' : 'Your party \u00b7 not read yet';
    paintPicks();
    paintBox();
  };

  function info() { return byId[state.species]; }
  function price() {
    var sp = info();
    return {
      ryoma: M.ryoma({ national: state.species, grades: state.grades, nature: state.nature, shiny: state.shiny, tier: state.tier }, sp && sp.role, R),
      oak: M.oak({ national: state.species, grades: state.grades, nature: state.nature, shiny: state.shiny, tier: state.tier, level: state.level }, sp && sp.rate, sp && sp.legend, R)
    };
  }

  function marks(m) {
    var tier = m.tier === 2 ? '▲' : m.tier === 1 ? '△' : '';
    return (m.shiny ? '★' : '') + tier;
  }

  // One click fills the calculator from a mon the save already describes.
  function fill(m) {
    state.species = m.national;
    if (Array.isArray(m.grades) && m.grades.length === 6) state.grades = m.grades.slice();
    state.nature = typeof m.nature === 'number' ? m.nature : 0;
    state.shiny = m.shiny === true;
    state.tier = m.tier === 1 || m.tier === 2 ? m.tier : 0;
    state.level = Math.max(1, Math.min(100, m.level || 1));
    state.askTouched = false;
    paint();
  }

  function paintPicks() {
    $('picks').innerHTML = party.map(function (m, i) {
      var sp = byId[m.national], mk = marks(m);
      return '<button type="button" class="pick' + (m.national === state.species ? ' on' : '') + '" data-pick="' + i + '" title="' + sp.name + '">' +
        '<b>' + sp.name + '</b><small>Lv ' + (m.level || 1) + (mk ? ' ' + mk : '') + '</small></button>';
    }).join('');
  }

  // The box, best potential first: what is worth carrying to the stall.
  var boxFind = '';
  function paintBox() {
    var q = boxFind.toLowerCase();
    var list = box.filter(function (m) { return !q || byId[m.national].name.toLowerCase().indexOf(q) >= 0; })
      .map(function (m) { return { m: m, p: M.potential(m.grades) }; })
      .sort(function (a, b) { return b.p - a.p || byId[a.m.national].name.localeCompare(byId[b.m.national].name); });
    $('boxn').textContent = box.length + ' · best first';
    $('boxgrid').innerHTML = list.length ? list.map(function (r) {
      var m = r.m, sp = byId[m.national], mk = marks(m);
      return '<button type="button" class="bcard' + (m.national === state.species ? ' on' : '') + '" data-box="' + m.national + '">' +
        '<b>' + sp.name + (mk ? ' ' + mk : '') + '</b><small>Lv ' + (m.level || 1) + ' · pot ' + r.p.toFixed(2) + '</small></button>';
    }).join('') : '<div class="none">' + (box.length ? 'Nothing matches.' : 'No box read yet.') + '</div>';
  }

  function paintGrades() {
    $('grades').innerHTML = state.grades.map(function (g, i) {
      return '<button type="button" class="grade" data-g="' + g + '" data-slot="' + i + '">' + 'FEDCBAS'[g] + '</button>';
    }).join('');
    $('sum').textContent = '· sum ' + state.grades.reduce(function (a, b) { return a + b; }, 0);
  }

  function paint() {
    var sp = info();
    paintPicks();
    if (!$('box').hidden) paintBox();
    paintGrades();
    $('species').value = sp ? sp.name : '';
    $('nature').value = M.temperName(state.nature);
    $('tier').value = String(state.tier);
    $('shiny').checked = state.shiny;
    $('level').value = state.level;

    var p = M.potential(state.grades), suit = M.fits(sp && sp.role, M.temperName(state.nature));
    $('pot').textContent = p.toFixed(2);
    $('bar').style.width = Math.round(p * 100) + '%';
    $('fit').textContent = suit ? 'temper fits' : 'temper off';
    $('fit').style.color = suit ? '#f59e0b' : 'rgba(226,232,244,.42)';

    var pr = price();
    $('ryoma').className = 'offer' + (pr.ryoma === null ? ' no' : '');
    $('oak').className = 'offer' + (pr.oak === null ? ' no' : '');
    $('ryoma').querySelector('b').textContent = pr.ryoma === null ? "Won't buy" : money(pr.ryoma);
    $('oak').querySelector('b').textContent = pr.oak === null ? "Won't buy" : money(pr.oak);

    if (!state.askTouched) state.ask = Math.max(pr.ryoma || 0, pr.oak || 0) || M.lotStart(state.level, R);
    $('ask').value = state.ask;
    paintTax();

    var note = '';
    if (!sp) note = 'Pick a species.';
    else if (sp.legend) note = 'Oak never buys a legendary; Ryoma only a shiny or a titan.';
    else if (pr.ryoma === null) note = 'Ryoma only buys the Dratini line, shinies and titans.';
    else note = sp.name + ' · potential ' + p.toFixed(2) + ' · ' + (suit ? 'temper fits the role' : 'temper does not fit');
    if (sp) note += ' · the game starts the lot at ' + money(M.lotStart(state.level, R));
    $('note').textContent = note;
    paintItem();
  }

  function paintTax() {
    var t = M.taxOn(state.ask, state.tax);
    state.tax = t.tax;
    $('tax').value = t.tax;
    $('taxitem').value = t.tax;
    $('levy').textContent = '-' + money(t.levy);
    $('net').textContent = 'You keep ' + money(t.net);
  }

  function paintItem() {
    var it = itemOf(state.item);
    $('itemname').textContent = it.name;
    $('itemprice').textContent = money(it.price);
    $('sell').textContent = money(it.price);
    // A key item stays with its trainer: no Mart buys one back (mart.ts unsoldOf).
    $('buy').textContent = it.pocket === 'key' ? 'keeps it' : money(M.buyback(it.price));
    $('askitem').value = state.askItem;
    $('qty').value = state.qty;
    var total = state.askItem * state.qty, t = M.taxOn(total, state.tax);
    $('levyitem').textContent = '-' + money(t.levy);
    $('netitem').textContent = 'You keep ' + money(t.net);
    $('itemnote').innerHTML = state.qty + ' × ' + money(state.askItem) + ' = <b>' + money(total) +
      '</b> at the stall · ' + (it.pocket === 'key' ? 'the Mart never buys a key item back.'
        : 'the Mart would give ' + money(M.buyback(it.price) * state.qty) + ' for them.');
  }

  function setView(v) {
    state.view = v;
    $('calc').hidden = v !== 'calc';
    $('rates').hidden = v !== 'rates';
    $('ttl').textContent = v === 'calc' ? 'Pricing Card' : 'The Rates';
    $('chip').textContent = v === 'calc' ? 'Stall' : 'Editable';
    $('view').textContent = v === 'calc' ? 'Rates' : 'Calculator';
    $('foot').textContent = v === 'calc' ? 'The tax comes off each sale' : 'Real numbers, unless you say otherwise';
  }

  $('picks').addEventListener('click', function (e) {
    var b = e.target.closest('[data-pick]');
    if (b) fill(party[Number(b.getAttribute('data-pick'))]);
  });

  function boxShown(on) {
    $('box').hidden = !on;
    if (on) { $('boxfind').value = ''; boxFind = ''; paintBox(); $('boxfind').focus(); }
  }
  $('boxbtn').addEventListener('click', function () { boxShown(true); });
  $('boxx').addEventListener('click', function () { boxShown(false); });
  $('box').addEventListener('click', function (e) { if (e.target === $('box')) boxShown(false); });
  $('boxfind').addEventListener('input', function (e) { boxFind = String(e.target.value); paintBox(); });
  $('boxgrid').addEventListener('click', function (e) {
    var b = e.target.closest('[data-box]');
    if (!b) return;
    var n = Number(b.getAttribute('data-box'));
    for (var i = 0; i < box.length; i++) if (box[i].national === n) { fill(box[i]); break; }
    boxShown(false);
  });

  $('grades').addEventListener('click', function (e) {
    var b = e.target.closest('[data-slot]');
    if (!b) return;
    var i = Number(b.getAttribute('data-slot'));
    var next = (state.grades[i] + 1) % 7;
    var sum = state.grades.reduce(function (a, c) { return a + c; }, 0);
    if (sum - state.grades[i] + next > 18) return; // the game's budget: all C is 18
    state.grades[i] = next;
    paint();
  });

  $('species').addEventListener('change', function (e) {
    var sp = byName[String(e.target.value).toLowerCase()];
    if (!sp) { $('species').value = ''; return; }
    state.species = sp.id;
    state.askTouched = false;
    paint();
  });
  $('nature').addEventListener('change', function (e) {
    state.nature = Math.max(0, M.TEMPERS.indexOf(e.target.value));
    paint();
  });
  $('tier').addEventListener('change', function (e) { state.tier = Number(e.target.value) || 0; paint(); });
  $('shiny').addEventListener('change', function (e) { state.shiny = e.target.checked; paint(); });
  $('level').addEventListener('change', function (e) {
    state.level = Math.max(1, Math.min(100, Number(e.target.value) || 1));
    paint();
  });

  $('ask').addEventListener('input', function (e) {
    state.askTouched = true;
    state.ask = Math.max(1, Number(e.target.value) || 1);
    paintTax();
  });
  $('tax').addEventListener('input', function (e) { state.tax = Number(e.target.value) || 0; paintTax(); paintItem(); });
  $('taxitem').addEventListener('input', function (e) { state.tax = Number(e.target.value) || 0; paintTax(); paintItem(); });

  $('pass').addEventListener('click', function () {
    var pr = price(), target = Math.max(pr.ryoma || 0, pr.oak || 0) || state.ask;
    state.ask = Math.ceil(target / (Math.max(0, 100 - state.tax) / 100));
    state.askTouched = true;
    paintTax();
  });
  $('ryoma').addEventListener('click', function () {
    var v = price().ryoma;
    if (v !== null) { state.ask = v; state.askTouched = true; paintTax(); }
  });
  $('oak').addEventListener('click', function () {
    var v = price().oak;
    if (v !== null) { state.ask = v; state.askTouched = true; paintTax(); }
  });

  $('modes').addEventListener('click', function (e) {
    var b = e.target.closest('[data-mode]');
    if (!b) return;
    state.mode = b.getAttribute('data-mode');
    Array.prototype.forEach.call($('modes').children, function (x) { x.classList.toggle('on', x === b); });
    $('mon').hidden = state.mode !== 'mon';
    $('item').hidden = state.mode !== 'item';
    itemMenuShown(false);
  });

  // The card's own item list. The browser draws a select's menu itself and no page can
  // restyle it, so this is a fixed sheet placed from the field: search on top, the price
  // on the right, a group per pocket, and it flips up when there is no room below.
  var POCKETS = { balls: 'Balls', tms: 'Technical machines', items: 'Items', key: 'Key items' };
  var POCKET_ORDER = ['balls', 'tms', 'items', 'key'];
  var itemFind = '', itemCursor = 0, itemRows = [];

  function itemOf(id) {
    for (var i = 0; i < ITEMS.length; i++) if (ITEMS[i].id === id) return ITEMS[i];
    return ITEMS[0];
  }

  function drawItemMenu() {
    var q = itemFind.trim().toLowerCase(), out = '';
    itemRows = [];
    POCKET_ORDER.forEach(function (pocket) {
      var group = ITEMS.filter(function (it) {
        return it.pocket === pocket && (!q || it.name.toLowerCase().indexOf(q) >= 0);
      });
      if (!group.length) return;
      out += '<div class="grp">' + POCKETS[pocket] + '</div>';
      group.forEach(function (it) {
        var i = itemRows.length;
        itemRows.push(it);
        out += '<div class="opt' + (it.id === state.item ? ' on' : '') + (i === itemCursor ? ' cursor' : '') +
          '" data-it="' + i + '"><span class="dot"></span><span class="nm">' + it.name +
          '</span><span class="pr">' + money(it.price) + '</span></div>';
      });
    });
    $('itemlist').innerHTML = out || '<div class="mempty">Nothing matches.</div>';
    if (itemCursor >= itemRows.length) itemCursor = Math.max(0, itemRows.length - 1);
    var cur = $('itemlist').querySelector('.cursor');
    if (cur && cur.scrollIntoView) cur.scrollIntoView({ block: 'nearest' });
  }

  // The sheet is fixed, so it has to follow the field by hand whenever the card's own
  // body scrolls under it.
  function placeItemMenu() {
    var field = $('itemfield'), menu = $('itemmenu'), r = field.getBoundingClientRect();
    menu.style.left = r.left + 'px';
    menu.style.width = r.width + 'px';
    menu.style.top = (r.bottom + 4) + 'px';
    var box = menu.getBoundingClientRect();
    if (box.bottom > window.innerHeight - 8) menu.style.top = Math.max(4, r.top - box.height - 4) + 'px';
  }

  function itemMenuShown(on) {
    $('itemmenu').hidden = !on;
    $('itemfield').classList.toggle('open', on);
    if (!on) return;
    itemFind = '';
    $('itemfind').value = '';
    itemCursor = 0;
    drawItemMenu();
    placeItemMenu();
    $('itemfind').focus();
  }

  function pickItem(it) {
    if (!it) return;
    state.item = it.id;
    state.askItem = it.price;
    itemMenuShown(false);
    paintItem();
  }

  $('itemfield').addEventListener('click', function () { itemMenuShown($('itemmenu').hidden); });
  $('itemfind').addEventListener('input', function (e) { itemFind = e.target.value; itemCursor = 0; drawItemMenu(); });
  $('itemlist').addEventListener('mousedown', function (e) {
    var b = e.target.closest('[data-it]');
    if (!b) return;
    e.preventDefault();
    pickItem(itemRows[Number(b.getAttribute('data-it'))]);
  });
  document.addEventListener('keydown', function (e) {
    if ($('itemmenu').hidden) return;
    if (e.key === 'Escape') { itemMenuShown(false); return; }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      itemCursor = (itemCursor + (e.key === 'ArrowDown' ? 1 : itemRows.length - 1)) % Math.max(1, itemRows.length);
      drawItemMenu();
    } else if (e.key === 'Enter') {
      e.preventDefault();
      pickItem(itemRows[itemCursor]);
    }
  }, true);
  document.addEventListener('mousedown', function (e) {
    if ($('itemmenu').hidden) return;
    if (!e.target.closest('#pcz-itemmenu') && !e.target.closest('#pcz-itemfield')) itemMenuShown(false);
  }, true);
  $('body').addEventListener('scroll', function () { if (!$('itemmenu').hidden) placeItemMenu(); });
  window.addEventListener('resize', function () { if (!$('itemmenu').hidden) itemMenuShown(false); });

  // The game reads the wheel on the window and zooms the world with it (main.ts), which
  // is why nothing in here would scroll. Its own panels stop the wheel at their root and
  // the page scrolls them normally; the card does the same, so every list in it scrolls.
  el.addEventListener('wheel', function (e) { e.stopPropagation(); }, { passive: true });
  $('qty').addEventListener('input', function (e) {
    state.qty = Math.max(1, Math.min(999, Number(e.target.value) || 1));
    paintItem();
  });
  $('askitem').addEventListener('input', function (e) {
    state.askItem = Math.max(1, Number(e.target.value) || 1);
    paintItem();
  });
  $('mart').addEventListener('click', function () {
    var it = ITEMS.filter(function (x) { return x.id === state.item; })[0];
    state.askItem = it ? it.price : R.itemFallback;
    paintItem();
  });

  $('view').addEventListener('click', function () { setView(state.view === 'calc' ? 'rates' : 'calc'); });
  $('x').addEventListener('click', function () { setShown(false); });

  // The rates face: every knob in math.js, the game's numbers to start.
  var KNOBS = {
    d147: function (v) { R.d147 = v; }, d148: function (v) { R.d148 = v; }, d149: function (v) { R.d149 = v; },
    otherShiny: function (v) { R.otherShiny = v; }, otherTitan: function (v) { R.otherTitan = v; }, round: function (v) { R.round = v; },
    low: function (v) { R.low = v; }, high: function (v) { R.high = v; }, suits: function (v) { R.suits = v; }, shiny: function (v) { R.shiny = v; },
    tier0: function (v) { R.tier[0] = v; }, tier1: function (v) { R.tier[1] = v; }, tier2: function (v) { R.tier[2] = v; },
    oakPotential: function (v) { R.oakPotential = v; }, oakLevel: function (v) { R.oakLevel = v; }, oakShiny: function (v) { R.oakShiny = v; },
    oakRound: function (v) { R.oakRound = v; },
    listBase: function (v) { R.listBase = v; }, listLevel: function (v) { R.listLevel = v; }, itemFallback: function (v) { R.itemFallback = v; }
  };
  function knobValue(k) {
    if (k === 'tier0') return R.tier[0];
    if (k === 'tier1') return R.tier[1];
    if (k === 'tier2') return R.tier[2];
    return R[k];
  }
  var knobInputs = el.querySelectorAll('[data-k]');
  Array.prototype.forEach.call(knobInputs, function (inp) {
    var k = inp.getAttribute('data-k');
    inp.value = knobValue(k);
    inp.addEventListener('input', function () {
      KNOBS[k](Number(inp.value) || 0);
      paint();
    });
  });
  $('reset').addEventListener('click', function () {
    R = JSON.parse(JSON.stringify(M.DEFAULTS));
    Array.prototype.forEach.call(knobInputs, function (inp) { inp.value = knobValue(inp.getAttribute('data-k')); });
    paint();
  });

  $('bands').innerHTML = M.OAK_BANDS.map(function (b) {
    return '<div class="band"><small>catch ' + b[0] + '+</small><b>' + money(b[1]) + '</b></div>';
  }).join('');

  $('nature').innerHTML = M.TEMPERS.map(function (t) { return '<option value="' + t + '">' + t + '</option>'; }).join('');
  $('dex').innerHTML = SPECIES.map(function (s) { return '<option value="' + s.name + '">'; }).join('');
  state.item = ITEMS[0] ? ITEMS[0].id : 'pokeBall';
  state.askItem = ITEMS[0] ? ITEMS[0].price : 100;

  paint();
  setView('calc');
})();
