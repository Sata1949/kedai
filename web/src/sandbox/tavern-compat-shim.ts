// tavern-compat-shim.ts — C9 扩展 TavernHelper / SillyTavern 沙箱兼容桥源码片段。
//
// 从 boot-script.ts 抽离以守住 check-file-size 千行阈值,由 boot-script.ts 内联拼接进
// 沙箱 boot 脚本。依赖 boot-script 作用域内的:
//   variables, __kdGlobals, __KD_LOREBOOK__, __kdStatView, __kdFireEvent,
//   getVariables, replaceVariables, insertOrAssignVariables,
//   eventOn, eventOff, eventEmit, tavern_events, send, rpc, warn, Mvu

export const TAVERN_COMPAT_SHIM_JS = `
// ---- C9: TavernHelper 脚本按钮与扩展桥 ----
const __kdScriptButtons=[];
const getButtonEvent=function(name){return 'script_button_'+String(name??'');};
const getScriptButtons=function(){return __kdScriptButtons.map(function(b){return {name:b.name,visible:b.visible!==false};});};
const appendInexistentScriptButtons=function(list){
  const arr=Array.isArray(list)?list:[];
  const added=[];
  for(let i=0;i<arr.length;i++){
    const it=arr[i];if(!it||typeof it!=='object')continue;
    const name=typeof it.name==='string'?it.name.trim():'';if(!name)continue;
    if(__kdScriptButtons.some(function(b){return b.name===name;}))continue;
    const entry={name:name,visible:it.visible!==false};
    __kdScriptButtons.push(entry);added.push(entry);
  }
  if(added.length>0)send('script-buttons',{op:'append',buttons:added});
  return getScriptButtons();
};
const replaceScriptButtons=function(list){
  const arr=Array.isArray(list)?list:[];
  __kdScriptButtons.length=0;
  for(let i=0;i<arr.length;i++){
    const it=arr[i];if(!it||typeof it!=='object')continue;
    const name=typeof it.name==='string'?it.name.trim():'';if(!name)continue;
    __kdScriptButtons.push({name:name,visible:it.visible!==false});
  }
  send('script-buttons',{op:'replace',buttons:getScriptButtons()});
  return getScriptButtons();
};
const updateVariablesWith=function(updater,opts){
  const cur=getVariables(opts);
  if(typeof updater!=='function')return Promise.resolve(cur);
  return Promise.resolve().then(function(){return updater(cur);}).then(function(next){
    const finalVars=(next&&typeof next==='object')?next:cur;
    return replaceVariables(finalVars,opts).then(function(){
      if(!(opts&&opts.type==='global'))__kdFireEvent('mag_variable_updated',getVariables());
      return finalVars;
    });
  });
};
let __kdLastMsgIdCache=0;
const getLastMessageId=function(){return __kdLastMsgIdCache;};
const setChatMessages=function(messages,opts){
  const arr=Array.isArray(messages)?messages:[];
  return rpc('chat-messages-set',arr,opts&&typeof opts==='object'?opts:{});
};
const getCharLorebooks=function(){
  return __KD_LOREBOOK__?{primary:__KD_LOREBOOK__,additional:[]}:{primary:null,additional:[]};
};
const getTokenCountAsync=function(text){
  const s=String(text??'');
  return Promise.resolve(Math.ceil(s.length/3));
};
const generateRaw=function(){
  warn('[kedai] 当前隔离沙箱未开放 generateRaw（无外网/直连 LLM 权限），该功能已降级');
  return Promise.reject(new Error('当前沙箱环境暂不支持 generateRaw'));
};
const __kdSillyTavernCtx={
  get chat(){return [];},
  get characters(){return [];},
  get name1(){return '用户';},
  get name2(){return '';},
  get extensionSettings(){return __kdGlobals;},
  event_types:tavern_events,
  eventSource:Object.freeze({on:eventOn,off:eventOff,emit:eventEmit,once:function(ev,fn){const w=function(p){eventOff(ev,w);return fn(p);};return eventOn(ev,w);}}),
  saveSettingsDebounced:function(){rpc('global-save',__kdGlobals).catch(function(){});},
  getTokenCountAsync:getTokenCountAsync,
};
const SillyTavern=Object.freeze({getContext:function(){return __kdSillyTavernCtx;}});
globalThis.SillyTavern=SillyTavern;
globalThis.getButtonEvent=getButtonEvent;
globalThis.getScriptButtons=getScriptButtons;
globalThis.appendInexistentScriptButtons=appendInexistentScriptButtons;
globalThis.replaceScriptButtons=replaceScriptButtons;
globalThis.updateVariablesWith=updateVariablesWith;
globalThis.getLastMessageId=getLastMessageId;
globalThis.setChatMessages=setChatMessages;
globalThis.getCharLorebooks=getCharLorebooks;
globalThis.getTokenCountAsync=getTokenCountAsync;
globalThis.generateRaw=generateRaw;
`;
