import {readFileSync,writeFileSync} from "node:fs";
import {fileURLToPath} from "node:url";
const root=new URL("./",import.meta.url);
const modules=["core","messages","voice","integrations","modes","knowledge","today","lifecycle"];
const out=modules.map(n=>readFileSync(new URL("src/"+n+".js",root),"utf8")).join("");
new Function(out);
const target=fileURLToPath(new URL("dashboard.js",root));
if(process.argv.includes("--check")){if(readFileSync(target,"utf8")!==out)throw Error("Generated bundle is stale; run node dashboard/build.mjs");console.log("Dashboard bundle: exact source parity ("+modules.length+" domain files)");}else{writeFileSync(target,out);console.log("Built dashboard.js");}
