const fs=require('fs'),path=require('path'),assert=require('assert/strict');
const root=path.resolve(__dirname,'../../..'),changes=[];
for(const name of ['lib','raymath','rlgl']){
 const file=path.resolve(root,'../foster-raylib/src',name+'.fos'),original=fs.readFileSync(file,'utf8'),lines=original.split(/(?<=\n)/);
 for(let i=0;i<lines.length;i++){
  const builder=lines[i].match(/let arguments = CArguments\.(empty\(\)|with_capacity\((\d+)\))/);
  if(!builder)continue;
  let j=i+1,count=0;
  while(j<lines.length&&/^\s+arguments\.(integer|floating)\([^\r\n]*\)\s*$/.test(lines[j])){count++;j++;}
  if(!count||!/^\s+let value = try (bridge\(\)|self\.value)\.(call|create)/.test(lines[j]))continue;
  const declaration=lines.slice(0,i).reverse().find(l=>/^\s*(pub )?func /.test(l))?.trim();assert(declaration);
  if(builder[2])assert.equal(+builder[2],count*8,declaration);
  else lines[i]=lines[i].replace('CArguments.empty()',`CArguments.with_capacity(${count*8})`);
  changes.push({file:path.relative(root,file).replaceAll('\\','/'),line:i+1,slots:count,bytes:count*8,declaration});
 }
 fs.writeFileSync(file,lines.join(''));
}
assert(changes.length>100);fs.writeFileSync(path.join(root,'target/research/doom-packing-2026-11-12/packet-capacities.json'),JSON.stringify(changes,null,2)+'\n');
console.log(JSON.stringify({updated:changes.length,byModule:Object.fromEntries(['lib','raymath','rlgl'].map(n=>[n,changes.filter(x=>x.file.endsWith('/'+n+'.fos')).length]))}));
