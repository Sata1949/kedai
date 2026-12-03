// lodash-zod-shim.ts — 沙箱内联 Lodash 扩展子集 + MVU Schema / Zod 轻桩源码字符串
// 独立成兄弟模块,保持 boot-script.ts < 1000 行;用 String.raw 保证正则反斜杠不被模板字面量吃掉。
// 注意:_.get 的 stat_data 叶子解包(Array.isArray(v)&&v.length>=1 → v[0])与 mvu/unwrap.ts 的
// unwrapStatLeaf 语义同步,改动必须双侧同改。

export const LODASH_ZOD_SHIM_JS: string = String.raw`
// ---- lodash 扩展子集(保留 stat_data 叶子 [新值,原因] 自动取 [0]) ----
const __kdToPath=(p)=>{
  if(Array.isArray(p))return p.map(String).filter((s)=>s.length>0);
  if(typeof p==='number')return [String(p)];
  if(typeof p!=='string'||p==='')return [];
  const segs=[];
  const re=/[^.[\]]+|\[(?:'([^']*)'|"([^"]*)"|([^\]]*))\]/g;
  let m;
  while((m=re.exec(p))!==null){const s=m[1]??m[2]??m[3]??m[0];if(s!=='')segs.push(s);}
  return segs;
};
const __kdPathRead=(obj,path)=>{
  if(path==='')return obj;
  const segs=__kdToPath(path);
  if(segs.length===0)return path===''?obj:undefined;
  if(segs.some((s)=>FORBIDDEN.has(s)))return undefined;
  let cur=obj;
  for(const seg of segs){if(cur===null||cur===undefined||typeof cur!=='object')return undefined;cur=cur[seg];}
  return cur;
};
const __kdPathWrite=(obj,path,value)=>{
  if(obj===null||obj===undefined||typeof obj!=='object')return obj;
  if(path===''){if(typeof value==='object'&&value!==null)Object.assign(obj,value);return obj;}
  const segs=__kdToPath(path);
  if(segs.length===0||segs.some((s)=>FORBIDDEN.has(s)))return obj;
  let cur=obj;
  for(let i=0;i<segs.length-1;i++){
    const seg=segs[i];const next=cur[seg];const isIdx=/^\d+$/.test(segs[i+1]);
    if(typeof next!=='object'||next===null){const created=isIdx?[]:{};cur[seg]=created;cur=created;}
    else cur=next;
  }
  cur[segs[segs.length-1]]=value;
  return obj;
};
const __kdPathUnset=(obj,path)=>{
  if(obj===null||obj===undefined||typeof obj!=='object')return true;
  const segs=__kdToPath(path);
  if(segs.length===0)return true;
  if(segs.some((s)=>FORBIDDEN.has(s)))return false;
  let cur=obj;
  for(let i=0;i<segs.length-1;i++){
    if(cur===null||cur===undefined||typeof cur!=='object')return true;
    cur=cur[segs[i]];
  }
  if(cur===null||cur===undefined||typeof cur!=='object')return true;
  return delete cur[segs[segs.length-1]];
};
const __kdPathHas=(obj,path)=>{
  if(obj===null||obj===undefined||typeof obj!=='object')return false;
  const segs=__kdToPath(path);
  if(segs.length===0||segs.some((s)=>FORBIDDEN.has(s)))return false;
  let cur=obj;
  for(const seg of segs){
    if(cur===null||cur===undefined||typeof cur!=='object')return false;
    if(!Object.prototype.hasOwnProperty.call(cur,seg))return false;
    cur=cur[seg];
  }
  return true;
};
const __kdIsPlainObject=(v)=>{
  if(v===null||typeof v!=='object'||Array.isArray(v))return false;
  const proto=Object.getPrototypeOf(v);
  return proto===null||proto===Object.prototype;
};
const __kdCloneDeep=(v,seen)=>{
  if(v===null||typeof v!=='object')return v;
  if(v instanceof Date)return new Date(v.getTime());
  if(v instanceof RegExp)return new RegExp(v.source,v.flags);
  const map=seen||new WeakMap();
  if(map.has(v))return map.get(v);
  if(Array.isArray(v)){const arr=[];map.set(v,arr);for(let i=0;i<v.length;i++)arr[i]=__kdCloneDeep(v[i],map);return arr;}
  if(v instanceof Map){const m=new Map();map.set(v,m);v.forEach((val,k)=>m.set(__kdCloneDeep(k,map),__kdCloneDeep(val,map)));return m;}
  if(v instanceof Set){const s=new Set();map.set(v,s);v.forEach((val)=>s.add(__kdCloneDeep(val,map)));return s;}
  const out={};map.set(v,out);
  for(const k of Object.keys(v))out[k]=__kdCloneDeep(v[k],map);
  return out;
};
const __kdIsEqual=(a,b,seen)=>{
  if(Object.is(a,b))return true;
  if(a===null||b===null||typeof a!=='object'||typeof b!=='object')return false;
  if(a instanceof Date&&b instanceof Date)return a.getTime()===b.getTime();
  if(a instanceof RegExp&&b instanceof RegExp)return a.source===b.source&&a.flags===b.flags;
  if(Array.isArray(a)!==Array.isArray(b))return false;
  const map=seen||new WeakMap();
  if(map.get(a)===b)return true;
  map.set(a,b);
  if(Array.isArray(a)){
    if(a.length!==b.length)return false;
    for(let i=0;i<a.length;i++)if(!__kdIsEqual(a[i],b[i],map))return false;
    return true;
  }
  const ka=Object.keys(a),kb=Object.keys(b);
  if(ka.length!==kb.length)return false;
  for(const k of ka){if(!Object.prototype.hasOwnProperty.call(b,k)||!__kdIsEqual(a[k],b[k],map))return false;}
  return true;
};
const __kdMergeOne=(target,src)=>{
  if(!src||typeof src!=='object')return target;
  for(const k of Object.keys(src)){
    if(FORBIDDEN.has(k))continue;
    const sv=src[k],tv=target[k];
    if(__kdIsPlainObject(sv)){
      target[k]=__kdMergeOne(__kdIsPlainObject(tv)?tv:{},sv);
    }else if(Array.isArray(sv)){
      target[k]=__kdCloneDeep(sv);
    }else if(sv!==undefined){
      target[k]=sv;
    }
  }
  return target;
};
const __kdFlattenKeys=(args)=>{
  const out=[];
  for(const a of args){if(Array.isArray(a))for(const x of a)out.push(x);else if(a!==undefined)out.push(a);}
  return out;
};
const __kdForEach=(col,fn)=>{
  if(col===null||col===undefined||typeof fn!=='function')return col;
  if(Array.isArray(col)){
    for(let i=0;i<col.length;i++){if(fn(col[i],i,col)===false)break;}
  }else if(typeof col==='object'){
    const keys=Object.keys(col);
    for(let i=0;i<keys.length;i++){const k=keys[i];if(fn(col[k],k,col)===false)break;}
  }
  return col;
};
const _=Object.freeze({
  get:(obj,path,def)=>{let v=__kdPathRead(obj,path);if(Array.isArray(v)&&v.length>=1)v=v[0];return v===undefined||v===null?def:v;},
  set:(obj,path,value)=>__kdPathWrite(obj,path,value),
  unset:(obj,path)=>__kdPathUnset(obj,path),
  has:(obj,path)=>__kdPathHas(obj,path),
  forEach:__kdForEach,
  each:__kdForEach,
  isEmpty:(v)=>{
    if(v===null||v===undefined)return true;
    if(Array.isArray(v)||typeof v==='string')return v.length===0;
    if(v instanceof Map||v instanceof Set)return v.size===0;
    if(typeof v==='object')return Object.keys(v).length===0;
    return true;
  },
  clamp:function(num,lower,upper){
    const n=Number(num);
    if(arguments.length<=2){const hi=Number(lower);return n>hi?hi:n;}
    const lo=Number(lower),hi=Number(upper);
    return n<lo?lo:(n>hi?hi:n);
  },
  cloneDeep:(v)=>__kdCloneDeep(v),
  isEqual:(a,b)=>__kdIsEqual(a,b),
  merge:(target,...sources)=>{
    const dst=target&&typeof target==='object'?target:{};
    for(const s of sources)__kdMergeOne(dst,s);
    return dst;
  },
  pick:(obj,...paths)=>{
    const out={};
    if(obj===null||obj===undefined||typeof obj!=='object')return out;
    for(const p of __kdFlattenKeys(paths)){
      if(__kdPathHas(obj,p))__kdPathWrite(out,p,__kdPathRead(obj,p));
    }
    return out;
  },
  omit:(obj,...paths)=>{
    if(obj===null||obj===undefined||typeof obj!=='object')return {};
    const out=__kdCloneDeep(obj);
    for(const p of __kdFlattenKeys(paths))__kdPathUnset(out,p);
    return out;
  },
  isPlainObject:__kdIsPlainObject,
  isNil:(v)=>v===null||v===undefined,
  debounce:(fn,wait=0)=>{
    let timer=null,lastArgs=null,lastThis=null;
    const invoke=()=>{const a=lastArgs,t=lastThis;lastArgs=null;lastThis=null;timer=null;return fn.apply(t,a||[]);};
    const wrapped=function(...args){
      lastArgs=args;lastThis=this;
      if(timer!==null&&typeof clearTimeout==='function')clearTimeout(timer);
      if(typeof setTimeout==='function')timer=setTimeout(invoke,Number(wait)||0);
      else return invoke();
    };
    wrapped.cancel=()=>{if(timer!==null&&typeof clearTimeout==='function')clearTimeout(timer);timer=null;lastArgs=null;lastThis=null;};
    wrapped.flush=()=>{if(timer!==null){if(typeof clearTimeout==='function')clearTimeout(timer);return invoke();}};
    return wrapped;
  },
  throttle:(fn,wait=0)=>{
    let lastTime=0,timer=null,lastArgs=null,lastThis=null;
    const ms=Number(wait)||0;
    const wrapped=function(...args){
      const now=Date.now();const rem=ms-(now-lastTime);
      if(rem<=0||rem>ms){
        if(timer!==null&&typeof clearTimeout==='function'){clearTimeout(timer);timer=null;}
        lastTime=now;return fn.apply(this,args);
      }
      lastArgs=args;lastThis=this;
      if(timer===null&&typeof setTimeout==='function'){
        timer=setTimeout(()=>{lastTime=Date.now();timer=null;const a=lastArgs,t=lastThis;lastArgs=null;lastThis=null;fn.apply(t,a||[]);},rem);
      }
    };
    wrapped.cancel=()=>{if(timer!==null&&typeof clearTimeout==='function')clearTimeout(timer);timer=null;lastTime=0;lastArgs=null;lastThis=null;};
    return wrapped;
  },
});
// ---- MVU Schema 注册与轻量链式 Zod 桩(兼容 WuWa/小兔子/碧蓝航线 MVU Zod 脚本) ----
const __kdMvuSchemas=[];
const registerMvuSchema=function(schema){__kdMvuSchemas.push(schema);return schema;};
const __kdMakeZod=(kind,meta)=>{
  const cfg=Object.assign({kind,transforms:[],hasDefault:false,defaultVal:undefined,hasCatch:false,catchVal:undefined,coerce:null,shape:null},meta||{});
  const derive=(patch)=>__kdMakeZod(cfg.kind,Object.assign({},cfg,{transforms:cfg.transforms.slice()},patch));
  const evalVal=(v)=>{
    let val=v;
    if(val===undefined&&cfg.hasDefault)val=typeof cfg.defaultVal==='function'?cfg.defaultVal():__kdCloneDeep(cfg.defaultVal);
    if(val!==undefined&&val!==null&&cfg.coerce){
      if(cfg.coerce==='number')val=Number(val);
      else if(cfg.coerce==='string')val=String(val);
      else if(cfg.coerce==='boolean')val=Boolean(val);
      else if(cfg.coerce==='date')val=new Date(val);
    }
    if(cfg.kind==='object'&&cfg.shape&&val&&typeof val==='object'&&!Array.isArray(val)){
      const res=Object.assign({},val);
      for(const k of Object.keys(cfg.shape)){
        const sub=cfg.shape[k];
        if(sub&&typeof sub.parse==='function'&&(k in res||sub._def&&sub._def.hasDefault)){
          res[k]=sub.parse(res[k]);
        }
      }
      val=res;
    }
    for(const tf of cfg.transforms)val=tf(val);
    return val;
  };
  const node={
    _def:cfg,
    shape:cfg.shape||undefined,
    options:cfg.options||undefined,
    default:(d)=>derive({hasDefault:true,defaultVal:d}),
    prefault:(d)=>derive({hasDefault:true,defaultVal:d}),
    optional:()=>derive({optional:true}),
    nullable:()=>derive({nullable:true}),
    nullish:()=>derive({optional:true,nullable:true}),
    min:()=>derive({}),
    max:()=>derive({}),
    int:()=>derive({}),
    positive:()=>derive({}),
    nonnegative:()=>derive({}),
    negative:()=>derive({}),
    finite:()=>derive({}),
    length:()=>derive({}),
    nonempty:()=>derive({}),
    regex:()=>derive({}),
    email:()=>derive({}),
    url:()=>derive({}),
    trim:()=>derive({transforms:cfg.transforms.concat([(x)=>typeof x==='string'?x.trim():x])}),
    toLowerCase:()=>derive({transforms:cfg.transforms.concat([(x)=>typeof x==='string'?x.toLowerCase():x])}),
    toUpperCase:()=>derive({transforms:cfg.transforms.concat([(x)=>typeof x==='string'?x.toUpperCase():x])}),
    transform:(fn)=>derive({transforms:typeof fn==='function'?cfg.transforms.concat([fn]):cfg.transforms}),
    describe:(d)=>derive({description:d}),
    meta:(m)=>derive({meta:m}),
    brand:()=>derive({}),
    readonly:()=>derive({}),
    refine:()=>derive({}),
    superRefine:()=>derive({}),
    pipe:(other)=>other&&typeof other.parse==='function'?other:derive({}),
    catch:(c)=>derive({hasCatch:true,catchVal:c}),
    or:()=>derive({}),
    and:()=>derive({}),
    array:()=>__kdMakeZod('array',{item:node}),
    extend:(extra)=>derive({shape:Object.assign({},cfg.shape||{},extra||{})}),
    merge:(other)=>derive({shape:Object.assign({},cfg.shape||{},(other&&other.shape)||{})}),
    pick:(mask)=>{const s={};if(cfg.shape&&mask)for(const k of Object.keys(mask))if(mask[k]&&k in cfg.shape)s[k]=cfg.shape[k];return derive({shape:s});},
    omit:(mask)=>{const s=Object.assign({},cfg.shape||{});if(mask)for(const k of Object.keys(mask))if(mask[k])delete s[k];return derive({shape:s});},
    partial:()=>derive({}),
    passthrough:()=>derive({}),
    strict:()=>derive({}),
    catchall:()=>derive({}),
    parse:(v)=>{
      try{return evalVal(v);}
      catch(e){if(cfg.hasCatch)return typeof cfg.catchVal==='function'?cfg.catchVal(e):__kdCloneDeep(cfg.catchVal);throw e;}
    },
    safeParse:(v)=>{
      try{return {success:true,data:node.parse(v)};}
      catch(error){return {success:false,error};}
    },
    parseAsync:(v)=>Promise.resolve().then(()=>node.parse(v)),
    safeParseAsync:(v)=>Promise.resolve().then(()=>node.safeParse(v)),
  };
  return node;
};
const z=Object.freeze({
  object:(shape)=>__kdMakeZod('object',{shape:shape||{}}),
  string:()=>__kdMakeZod('string'),
  number:()=>__kdMakeZod('number'),
  boolean:()=>__kdMakeZod('boolean'),
  array:(item)=>__kdMakeZod('array',{item}),
  record:(k,v)=>__kdMakeZod('record',{key:k,val:v}),
  enum:(vals)=>{const o={};if(Array.isArray(vals))for(const x of vals)o[x]=x;const n=__kdMakeZod('enum',{options:vals||[]});n.Values=o;return n;},
  nativeEnum:(e)=>__kdMakeZod('nativeEnum',{enum:e}),
  union:(opts)=>__kdMakeZod('union',{options:opts||[]}),
  discriminatedUnion:(k,opts)=>__kdMakeZod('discriminatedUnion',{key:k,options:opts||[]}),
  literal:(v)=>__kdMakeZod('literal',{value:v}),
  tuple:(items)=>__kdMakeZod('tuple',{items:items||[]}),
  any:()=>__kdMakeZod('any'),
  unknown:()=>__kdMakeZod('unknown'),
  null:()=>__kdMakeZod('null'),
  undefined:()=>__kdMakeZod('undefined'),
  void:()=>__kdMakeZod('void'),
  never:()=>__kdMakeZod('never'),
  date:()=>__kdMakeZod('date'),
  preprocess:(fn,schema)=>__kdMakeZod('preprocess',{transforms:typeof fn==='function'?[fn,(x)=>schema&&typeof schema.parse==='function'?schema.parse(x):x]:[]}),
  lazy:(fn)=>__kdMakeZod('lazy',{getter:fn}),
  coerce:Object.freeze({
    number:()=>__kdMakeZod('number',{coerce:'number'}),
    string:()=>__kdMakeZod('string',{coerce:'string'}),
    boolean:()=>__kdMakeZod('boolean',{coerce:'boolean'}),
    date:()=>__kdMakeZod('date',{coerce:'date'}),
  }),
});
`;
