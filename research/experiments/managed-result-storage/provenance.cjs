// Record exact code and runtime identities for the application control run.
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const hash=b=>crypto.createHash('sha256').update(b).digest('hex');
function text(file){
 const b=fs.readFileSync(file),pe=b.readUInt32LE(0x3c),count=b.readUInt16LE(pe+6),start=pe+24+b.readUInt16LE(pe+20);
 for(let i=0;i<count;i++){
  const p=start+40*i;
  if(b.subarray(p,p+8).toString().split('\0')[0]==='.text'){
   const size=b.readUInt32LE(p+16),offset=b.readUInt32LE(p+20);
   return{sha256:hash(b.subarray(offset,offset+size)),size,rva:b.readUInt32LE(p+12)};
  }
 }
 throw Error('missing PE .text');
}
const root=path.resolve(process.argv[2]);
const identity=side=>{const dir=path.join(root,side),library=fs.readFileSync(path.join(dir,'runtime-library.txt'),'utf8');return{
 objectSha256:hash(fs.readFileSync(path.join(dir,'program.obj'))),
 entrySourceSha256:hash(fs.readFileSync(path.join(dir,'entry-source.rs'))),
 runtimeLibrarySha256:hash(fs.readFileSync(library)),text:text(path.join(dir,'benchmark.exe')),
};};
const before=identity('before'),after=identity('after');
assert.equal(before.objectSha256,after.objectSha256,'this Taker control expects no selected managed slots');
assert.equal(before.entrySourceSha256,after.entrySourceSha256);
assert.equal(before.runtimeLibrarySha256,after.runtimeLibrarySha256);
console.log(JSON.stringify({before,after,linkedTextIdentical:JSON.stringify(before.text)===JSON.stringify(after.text)},null,2));
