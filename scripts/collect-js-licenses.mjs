import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
const lock=JSON.parse(fs.readFileSync(path.join(root,'package-lock.json'),'utf8'));
const summary=[];
const licenseRoot=path.join(root,'licenses/javascript');
const expected=new Set();
for(const [relative,entry] of Object.entries(lock.packages)){
  if(!relative||!relative.startsWith('node_modules/'))continue;
  const source=path.join(root,relative);
  if(!fs.existsSync(source)){
    const name=entry.name??relative.slice(relative.lastIndexOf('node_modules/')+'node_modules/'.length);
    if(entry.version)expected.add(`${name.replaceAll('/','__')}-${entry.version}`);
    continue;
  }
  const manifest=JSON.parse(fs.readFileSync(path.join(source,'package.json'),'utf8'));
  const directoryName=`${manifest.name.replaceAll('/','__')}-${manifest.version}`;
  expected.add(directoryName);
  const destination=path.join(licenseRoot,directoryName);
  const files=fs.readdirSync(source).filter(name=>/^(licen[sc]e|copying|notice)(\.|$|-)/i.test(name)&&fs.statSync(path.join(source,name)).isFile());
  fs.mkdirSync(destination,{recursive:true});
  for(const file of files)fs.copyFileSync(path.join(source,file),path.join(destination,file));
  summary.push({name:manifest.name,version:manifest.version,license:manifest.license??entry.license??null,repository:manifest.repository??null,licenseFiles:files});
}
let removed=0;
if(fs.existsSync(licenseRoot)){
  const resolvedRoot=fs.realpathSync(licenseRoot);
  if(path.relative(root,resolvedRoot)!==path.join('licenses','javascript'))throw new Error('License directory must not redirect outside the workspace');
  for(const entry of fs.readdirSync(licenseRoot,{withFileTypes:true})){
    if(!entry.isDirectory()||entry.isSymbolicLink()||expected.has(entry.name))continue;
    const target=fs.realpathSync(path.join(licenseRoot,entry.name));
    if(path.dirname(target)!==resolvedRoot)throw new Error(`Unsafe license cleanup path: ${target}`);
    fs.rmSync(target,{recursive:true});
    removed++;
  }
}
fs.writeFileSync(path.join(root,'dependencies/javascript-licenses.json'),JSON.stringify(summary,null,2)+'\n');
console.log(`Collected licenses for ${summary.length} JavaScript packages; removed ${removed} obsolete package directories.`);
