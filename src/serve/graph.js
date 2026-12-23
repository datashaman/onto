"use strict";
function add(parent, tag, value) {
  const node = document.createElement(tag);
  node.textContent = value;
  (typeof parent === "string" ? el(parent) : parent).append(node);
  return node;
}
function button(parent, label, click) {
  const b = add(parent, "button", label);
  b.type = "button";
  b.onclick = click;
  return b;
}
function drawGraph(catalog, view, edges, openNode, openLink, heading, allEdges=false, target="result") {
  const names = Object.keys(catalog).sort();
  const neighbors = new Set();
  for (const direction of ["Incoming","Outgoing"]) {
    const reverse = direction === "Incoming";
    add(target,"h2",direction);
    const links = add(target,"ul","");
    for (const {from,to,label,forward,incoming} of edges) {
      if (view.name !== (reverse ? to : from)) continue;
      const li = add(links,"li","");
      const edge = from + "." + label;
      const b = button(li,edge + " → " + to,() => openLink(from,label,to,reverse));
      if(target==="result") b.id = direction + "-" + edge;
      if (view.edge === edge) b.setAttribute("aria-current","true");
      if (!forward) add(li,"span","Requires justification");
      else if (reverse && !incoming) add(li,"span","Source key unavailable for browsing");
      neighbors.add(reverse ? from : to);
    }
    if (!links.childElementCount) add(links,"li","None");
  }
  add(target,"h2",heading);
  const frame = add(target,"div","");
  frame.className="objectMap";
  if(target==="result") frame.id="map";
  const markerId=target==="result"?"arrow":"proposalArrow";
  const list = add(target,"ul","");
  const radius = names.length === 1 ? 0 : Math.max(150, names.length * 33);
  const width = radius * 2 + 240, height = radius * 2 + 160;
  function svg(parent, tag, attrs) {
    const node = document.createElementNS("http://www.w3.org/2000/svg",tag);
    for (const [attr,value] of Object.entries(attrs)) node.setAttribute(attr,value);
    parent.append(node);
    return node;
  }
  const canvas = svg(frame,"svg",{viewBox:"0 0 " + width + " " + height,width,height,"aria-hidden":true});
  const marker = svg(canvas,"marker",{id:markerId,markerWidth:7,markerHeight:8,refX:6,refY:4,orient:"auto"});
  svg(marker,"path",{d:"M0 0 L7 4 L0 8 Z",fill:"#417766"});
  const nodes = new Map();
  for (const [i,name] of names.entries()) {
    const angle = i * 2 * Math.PI / names.length;
    const x = width/2 - radius * Math.cos(angle), y = height/2 - radius * Math.sin(angle);
    const li = add(list,"li","");
    const b = button(li,name,() => openNode(name));
    b.id = "node-" + i;
    const links = Object.entries(catalog[name].links || {}).map(([label,l]) => label + " → " + l.to);
    add(li,"span",links.join(" · ") || "No outgoing links");
    nodes.set(name,{x,y,b});
  }
  const lanes = new Map();
  for (const {from,to,label} of edges) {
    const a = nodes.get(from), b = nodes.get(to);
    if (!a || !b) continue;
    const pair = JSON.stringify([from,to]);
    const lane = lanes.get(pair) || 0;
    lanes.set(pair,lane + 1);
    const dx = b.x-a.x, dy = b.y-a.y, length = Math.hypot(dx,dy) || 1;
    const bend = 32 + lane * 54;
    const x = (a.x+b.x)/2 - dy/length*bend, y = (a.y+b.y)/2 + dx/length*bend;
    const scale = a === b ? 0 : 1 / Math.max(Math.abs(x-b.x)/80,Math.abs(y-b.y)/23);
    const path = a === b ?
      `M${a.x-42} ${a.y-23} c-25 ${-55-lane*30} 109 ${-55-lane*30} 84 0` :
      `M${a.x} ${a.y} Q${x} ${y} ${b.x+(x-b.x)*scale} ${b.y+(y-b.y)*scale}`;
    const line = svg(canvas,"path",{d:path,stroke:"#417766","stroke-width":2,fill:"none","marker-end":"url(#"+markerId+")"});
    if (view.edge === from + "." + label) {
      line.setAttribute("stroke","#b46507");
      line.setAttribute("stroke-width",4);
    }
    const mid = line.getPointAtLength(line.getTotalLength()/2);
    const caption = svg(canvas,"text",{x:mid.x,y:mid.y,class:"edge"});
    caption.textContent = label;
    const control = target==="result" && el((view.name === from ? "Outgoing-" : "Incoming-") + from + "." + label);
    if (control || allEdges) {
      line.setAttribute("cursor","pointer");
      caption.setAttribute("cursor","pointer");
      line.onclick = caption.onclick = () => {
        if (!control) return openLink(from,label,to,false);
        control.focus({preventScroll:true}); control.click();
      };
    }
  }
  for (const [name,{x,y,b}] of nodes) {
    const g = svg(canvas,"g",{transform:`translate(${x} ${y})`,class:name === view.name ? "selected" : neighbors.has(name) ? "neighbor" : ""});
    svg(g,"rect",{x:-78,y:-22,width:156,height:44,rx:10});
    svg(g,"text",{}).textContent = name.length > 17 ? name.slice(0,16) + "…" : name;
    svg(g,"title",{}).textContent = name;
    g.onclick = () => { b.focus({preventScroll:true}); b.click(); };
  }
}
