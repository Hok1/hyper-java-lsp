use hyper_java_lsp::{meter,JavaFacts};
use hyper_lsp_core::{shared::Runtime,*};
use std::sync::Arc;
#[test] fn probe(){
 let k=std::env::var("CASE").unwrap();
 let dense=format!("interface Api {{{}}}",(0..6000).map(|i|format!("void method{i}(String name);\n")).collect::<String>());
 let text=match k.as_str(){
 "dense"|"pressure"=>dense,
 "flat"=>format!("class Api {{/*{}*/}}"," ".repeat(dense.len()-16)),
 _=>std::fs::read_to_string(&k).unwrap()
 };
 let b=Arc::new(Budget::new(100_000_000));
 let rt=Runtime::new("W","file:///fixture/",b.clone()).unwrap();
 let j=JavaFacts::install(&rt,1_000_000).unwrap();
 let s=rt.session("S").unwrap();
 let uri="file:///fixture/Api.java";
 rt.apply(&[Change::Saved{uri:uri.into(),text:text.as_str().into()}]).unwrap();
 let held=(k=="pressure").then(||b.reserve(100_000_000-b.in_use()-1_100_000).unwrap());
 let c=Cancellation::default();
 meter("pre");
 let result=s.facts_batch(&[s.view(j.analysis(),uri).unwrap()],&c);
 println!("REPORT {k} bytes={} parses={} lease_peak={} live={} error={:?}",text.len(),j.parses(),b.peak(),b.in_use(),result.as_ref().err());
 drop(result);drop(held);meter("end");
 if k=="pressure"{assert_eq!(j.parses(),0,"must refuse before allocating dense tree");}
}
