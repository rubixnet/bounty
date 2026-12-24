"use client";
import {useEffect,useState} from "react";
import {activateOnSpace} from "./controls";
import {useWorkbench} from "./workbench";

const poses={
  coding:["Coding","Hands-on time.","Changes by minute.","M9 13h4m6 0h4"],
  ai_paired:["AI paired","Clocks can overlap.","Agents outlast prompts.","M10 13h1m10 0h1"],
  spoof_alert:["Review pin","Inspect this.","Review evidence.","M9 12l4-2m7 4h2"],
  idle_autonomous:["Autonomous","Agent running.","Unattended time.","M9 14h3m8 0h3"],
  offline:["Offline","No connection.","Local buffering.","m9 13 2-2 2 2-2 2Zm10 0 2-2 2 2-2 2Z"],
};
const shells={
  "desk-bot":"M4 7h20l4 4v11H4Zm5 15v3m14-3v3",
  "terminal-cat":"M4 22V5l8 4h8l8-4v17ZM14 16l3 2-3 2",
  "crt-ghost":"M4 22V12Q4 4 16 5q12-1 12 7v10l-4 3-4-3-4 3-4-3-4 3Z",
  "minimal-led":"M8 21a8 8 0 1 1 16 0ZM6 21h20v3H6Zm7-12 2-1",
};

export type PipMood=keyof typeof poses;

export function Pip({mood="coding",caption}:{mood?:PipMood;caption?:string}){
  const {pip,ready}=useWorkbench();
  const [offline,setOffline]=useState(false);
  useEffect(()=>{
    if(caption)return;
    const sync=()=>setOffline(!navigator.onLine);
    sync();
    const events=new AbortController();
    for(const type of ["offline","online"])addEventListener(type,sync,{signal:events.signal});
    return ()=>events.abort();
  },[caption]);
  const pose=offline?"offline":mood;
  const [[last,poke],react]=useState<[PipMood,number]>([pose,0]);
  if(last!==pose)react([pose,0]);
  const [label,first,second,eyes]=poses[pose];
  const active=ready&&!caption;
  return <div className="pip" data-pip={pip} data-mood={pose}>
    <a href={active?"#pip-note":undefined} aria-label={active?"Poke Pip":undefined}
      onKeyDown={activateOnSpace} onClick={active?e=>{e.preventDefault();react([pose,poke+1]);}:undefined}>
      <svg strokeLinecap="round" aria-hidden="true" viewBox="0 0 32 28">
        <g key={`${pose}-${poke}`} className={poke?"poke":undefined}>
          <path d={shells[pip]}/><path d={eyes}/>
          <path d={pose==="spoof_alert"?"m16 1 3 3-3 3-3-3Z":"M16 3v3"}/>
        </g>
      </svg>
    </a>
    <span id="pip-note" aria-live="polite" aria-atomic="true">{caption||label}{poke>0&&<> · {poke%2?first:second}</>}</span>
  </div>;
}
