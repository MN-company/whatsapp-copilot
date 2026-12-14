//! Synthetic contextual dialogue-act classifier. Advisory only; no send/skip authority.
use std::{collections::BTreeSet,sync::LazyLock,sync::atomic::{AtomicU64,Ordering::Relaxed}};
use serde_json::{json,Value};
const VERSION:&str="bea-context-v2";
const DIM:usize=131072;
const N:usize=5;
const MIN_SCORE:f32=0.65;
const LABELS:[&str;N]=["answer_to_owner_question","new_request","acknowledgment","closing","uncertain_or_continuation"];
type Row<'a>=(&'a str,&'a str,bool,usize);
const BLOCKS:&[(usize,&[&str],&[&str],bool)]=&[
 (0,&["hai mangiato?","sei già arrivato?","vuoi un passaggio?","ti piace il film?","hai finito il lavoro?","riesci a partecipare?","hai ricevuto il file?","sei disponibile stasera?","ci sei domani?","ti va un caffè"],&["sì","no","certo","sisi","nope","si certo","non ancora","assolutamente sì","direi di sì","yes"],true),
 (0,&["quando parti?","a che ora ci vediamo?","quando torni?","quando inizia il corso?","a che ora stacchi?","quando ti serve?","quando puoi passare?"],&["domani","alle otto","stasera","tra poco","lunedì","verso le nove","nel pomeriggio","più tardi","sabato mattina","alle 18"],true),
 (0,&["dove sei?","dove ci troviamo?","dove l'hai lasciato?","dove vai stasera?","in che posto sei?","dove devo venire?"],&["a casa","in centro","in stazione","al bar","in ufficio","a scuola","qui davanti","in palestra","a Milano","in piazza"],true),
 (0,&["quanti siete?","quanto hai pagato?","quanti ne servono?","quanto manca?","quanto costa?"],&["due","tre","cinque","10","una ventina","circa quattro","20 euro","un paio","più o meno sei"],true),
 (1,&["ho appena finito","il file è pronto","sono arrivato","ok grazie","buona serata","ci sentiamo domani","il negozio chiude alle sette","ho visto il messaggio","ti mando il documento","oggi ho lezione"],&["mi mandi il link","puoi chiamarmi","a che ora passi","dove ci vediamo","e tu?","mi fai sapere quando","riesci a controllare","ok ma quanto costa","prima mi dici una cosa","mi confermi il posto","ti va di venire?","come mai non funziona"],true),
 (1,&["sto per uscire","ho ricevuto una mail","ho cambiato programma","domani lavoro","è arrivato il pacco"],&["mi dai una mano","quanto viene","quando parti","mi dici cosa ne pensi","sapresti consigliarmi","che facciamo dopo","mi giri la foto"],false),
 (2,&["ti ho inviato il file","ho prenotato il tavolo","la riunione è alle nove","il prezzo è venti euro","puoi ritirarlo in ufficio","ho sistemato tutto","il codice è già nel documento","ho spostato la consegna","è tutto confermato","ti ho mandato il link"],&["ok","grazie","perfetto","ricevuto","va bene","ok grazie","capito","ottimo","grazie mille","all right","got it"],true),
 (3,&["buona serata anche a te","ci sentiamo dopo","ho finito per oggi","ciao a presto","ti lascio riposare","è stato un piacere","grazie per la chiacchierata","domani ci aggiorniamo"],&["buonanotte","a domani","ciao ciao","a presto","buona notte","buon riposo","ci sentiamo","buona serata","bye","see you"],true),
 (4,&["hai mangiato?","sei pronto?","dove sei?","quando ci vediamo?","hai deciso?","quanto costa?","vuoi venire?"],&["boh","non so","forse","mah","dipende","mmm","vediamo","non saprei","magari","non ricordo"],true),
 (4,&["ho cambiato lavoro","oggi ho lezione","il prezzo è aumentato","ho appena finito","domani sono a casa","ho comprato il biglietto"],&["sì","domani","quello lì","così","boh","forse","non so","mah","eh","mmm"],true),
 (4,&["hai trovato il file?","quando parti?","sei ancora in ufficio?","hai pagato?"],&["sì","domani","a casa","no","alle otto"],false),
 (4,&["ho avuto una giornata difficile","la macchina non parte","sono in ritardo","ho perso il treno","ho un problema"],&["non so cosa fare","mi sento male","è andato tutto storto","non sono ancora arrivato","è un casino","non funziona niente"],false),

 (3,&["ti ho mandato tutto quello che mi avevi chiesto","oggi è stata una bella giornata","ho risolto l'ultimo problema","il documento è pronto per domani","ora sono finalmente a casa","grazie per avermi ascoltato","sono arrivato a destinazione","stasera mi riposo","è andato tutto bene","è stato bello rivederti"],&["buon proseguimento","buon rientro","buona continuazione","buon lavoro","buon viaggio","buona giornata","buon fine settimana","a risentirci presto","a venerdì","a mercoledì","sogni d'oro","un abbraccio a presto","see you soon","take care","have a nice day"],true),
 (3,&["devo uscire tra poco","adesso spengo il telefono","ora sono stanco","mi metto a riposare","grazie della compagnia","smetto di lavorare"],&["ciao ci sentiamo","buonanotte anche a te","riposa bene","dormi tranquillo","a domattina","ci si vede presto","ci sentiamo al tuo ritorno","buona notte e buon riposo","good night sleep well"],true),
 (2,&["il documento è nella cartella condivisa","ti ho fatto il bonifico","ho corretto il nome sulla lista","l'appuntamento è stato spostato alle quattro","la chiave è sul tavolo","la spedizione è partita","ti ho lasciato un posto","il preventivo è aggiornato","domani il negozio apre prima","ho avvisato tutti"],&["ok perfetto","grazie tante","ok preso nota","ricevuto tutto","va benone","ok grazie mille","ottimo grazie","ok ci siamo","tutto chiaro grazie","thx","thanks so much"],true),
 (1,&["ho appena ricevuto il documento","la lezione è finita","oggi non ci sono","sono già in viaggio","ti ho scritto tutto","ho sistemato il calendario","buon viaggio"],&["mi avvisi appena arrivi","ti va se ne discutiamo","mi diresti il motivo","mi spiegheresti meglio","mi sapresti dire il prezzo","mi dici se è ancora possibile","e per la prossima volta","mi fai un favore","ti posso chiedere una cosa","mi confermi se viene anche lui"],true),
 (4,&["ho appena ricevuto il documento","la lezione è finita","oggi non ci sono","sono già in viaggio","ti ho scritto tutto"],&["in teoria","non saprei proprio","più o meno","qualcosa del genere","eh già","mah vediamo","non ne sono sicuro","non ricordo"],true),
 (0,&["che giorno preferisci?","quale data ti va meglio?","quando hai la visita?","quando ti consegnano il pacco?","a che ora hai lezione?"],&["venerdì","mercoledì","giovedì","martedì","alle sette","alle 22","domani mattina","nel tardo pomeriggio","mezzogiorno"],true),
 (0,&["dove hai lasciato il telefono?","dove abiti?","dove si trova la scuola?","dove ti posso raggiungere?"],&["in camera","in garage","in biblioteca","a Firenze","in cucina","davanti all'ingresso","a Venezia","in sala"],true),
 (0,&["quante persone vengono?","quanto tempo ti serve?","quanti documenti ti mancano?","quanto hai speso?"],&["sette","otto","una decina","mezz'ora","circa venti","30","un'ora","cinquanta euro"],true),
 (4,&["che giorno preferisci?","dove hai lasciato il telefono?","quante persone vengono?","sei già arrivato?"],&["venerdì","in camera","sette","sì","no","alle sette"],false),
 (4,&["ho un problema con il computer","la macchina ha smesso di funzionare","è andata male la riunione","non riesco a trovare il documento"],&["ho già provato tutto","non so come risolvere","è ancora bloccato","non ho ricevuto risposta","non so che fare"],false),
];
const DEV:&[Row<'static>]=&[
 ("hai già pranzato","sì",true,0),
 ("sei riuscito a trovarlo","no",true,0),
 ("quando arrivi in città","domani",true,0),
 ("a che ora parte il pullman","alle sette",true,0),
 ("dove hai parcheggiato","in garage",true,0),
 ("dove mangiamo","in centro",true,0),
 ("quanti biglietti vuoi","quattro",true,0),
 ("quanto viene a testa","15 euro",true,0),
 ("are you free tonight?","yes",true,0),
 ("ti serve ancora","non più",true,0),
 ("il locale apre alle sei","e a che ora chiude",true,1),
 ("ho comprato i biglietti","mi dici quanto ti devo",true,1),
 ("ho appena cenato","e tu cosa fai domani",false,1),
 ("a presto","ma dove ci troviamo",true,1),
 ("ho finito il compito","mi dai una mano con il mio",true,1),
 ("ci sentiamo","mi confermi l'indirizzo",true,1),
 ("ho ritirato la busta","riesci a passare ora",false,1),
 ("ti mando una foto","puoi mandarla in pdf",true,1),
 ("sono a casa","where are you going tomorrow",true,1),
 ("grazie","mi spieghi questa cosa",true,1),
 ("ti ho mandato il preventivo","ok perfetto",true,2),
 ("la lezione è annullata","grazie per avermelo detto",true,2),
 ("il pacco è arrivato","ricevuto",true,2),
 ("ho finito la pratica","ottimo",true,2),
 ("domani si parte alle otto","va benissimo",true,2),
 ("ho fatto il pagamento","ok grazie",true,2),
 ("the meeting starts at ten","thanks",true,2),
 ("ho risolto l'errore","capito tutto",true,2),
 ("ho inoltrato la ricevuta","perfetto grazie",true,2),
 ("ora è disponibile","ok",true,2),
 ("devo andare a dormire","notte",true,3),
 ("ci sentiamo in settimana","a lunedì",true,3),
 ("ti auguro buon viaggio","grazie a presto",true,3),
 ("ora stacco","buona serata",true,3),
 ("a domani mattina","ci vediamo",true,3),
 ("è ora di andare","ciao a tutti",true,3),
 ("ti saluto","buon weekend",true,3),
 ("good night","sweet dreams",true,3),
 ("ti lascio al tuo lavoro","buon lavoro",true,3),
 ("ci aggiorniamo più avanti","a risentirci",true,3),
 ("hai già pranzato","boh",true,4),
 ("dove hai parcheggiato","non saprei",true,4),
 ("ho appena comprato un libro","sì",true,4),
 ("ho finito la spesa","domani",true,4),
 ("ho appena finito","quel coso",true,4),
 ("ti va di uscire","forse",true,4),
 ("sei riuscito a trovare il file","sì",false,4),
 ("quando arrivi in città","domani",false,4),
 ("quanto costa","non so",true,4),
 ("ho perso il portafogli","non so cosa fare",false,4),
];
const FINAL:&[Row<'static>]=&[
 ("hai ancora fame","sì",true,0),
 ("hai recuperato le chiavi","no",true,0),
 ("quando vieni a prendermi","stasera",true,0),
 ("che giorno ti conviene","venerdì",true,0),
 ("a che ora chiude la palestra","alle 22",true,0),
 ("dove hai messo il caricatore","in camera",true,0),
 ("quante persone arrivano","sette",true,0),
 ("quanto tempo ci vuole","mezz'ora",true,0),
 ("sono già sul treno","mi avvisi quando scendi",true,1),
 ("oggi sono in ufficio","ma a che ora esci",false,1),
 ("buona giornata","prima mi puoi dire il costo",true,1),
 ("ho fatto tutto","e per l'altro documento",true,1),
 ("grazie per ieri","ti va di rifarlo",true,1),
 ("ci vediamo in settimana","mi giri la posizione",true,1),
 ("ho perso il numero","could you send it again",true,1),
 ("ho trovato l'appartamento","quanto chiedono di affitto",false,1),
 ("la visita è stata confermata","grazie tante",true,2),
 ("ho aggiornato il foglio","ok preso nota",true,2),
 ("la foto è nel gruppo","perfetto",true,2),
 ("la consegna è arrivata","ricevuto tutto",true,2),
 ("ho controllato e va bene","ok capito",true,2),
 ("the order was accepted","great thanks",true,2),
 ("ho spostato l'incontro","va benone",true,2),
 ("ti ho già inoltrato tutto","ok grazie mille",true,2),
 ("ora vado a letto","sogni d'oro",true,3),
 ("ci sentiamo nei prossimi giorni","a presto allora",true,3),
 ("ti saluto che devo uscire","buon proseguimento",true,3),
 ("ho finito per questa sera","buona notte",true,3),
 ("ci vediamo la prossima settimana","a martedì",true,3),
 ("goodbye for now","see you later",true,3),
 ("ti auguro una bella giornata","anche a te buona giornata",true,3),
 ("stacco qui","ciao un abbraccio",true,3),
 ("hai ancora fame","non lo so",true,4),
 ("quando vieni a prendermi","stasera",false,4),
 ("hai recuperato le chiavi","sì",false,4),
 ("ho appena chiuso il negozio","sì",true,4),
 ("oggi ho fatto un sacco di cose","venerdì",true,4),
 ("ho cambiato indirizzo","quello lì",true,4),
 ("quando ci incontriamo","dipende un po'",true,4),
 ("è successo un incidente","non so come fare",false,4),
];
const V2_FINAL:&[Row<'static>]=&[
 ("hai già fatto la spesa","sì",true,0),
 ("sei riuscito a prenotare","non ancora",true,0),
 ("quando vai dal dentista","giovedì",true,0),
 ("a che ora ti libero","alle undici",true,0),
 ("dove ti incontro all'uscita","in piazza",true,0),
 ("dove hai lasciato la borsa","in cucina",true,0),
 ("quanti posti ci sono","otto",true,0),
 ("quanto dura la prova","un'ora",true,0),
 ("which day are you coming?","tomorrow",true,0),
 ("hai ancora bisogno del libro","no",true,0),
 ("ti ho risposto alla mail","mi dici se l'hai allegato",true,1),
 ("sono già arrivato al locale","e quanto viene a testa",true,1),
 ("ho appena fatto benzina","mi giri l'indirizzo esatto",false,1),
 ("buona notte","ma mi puoi confermare il turno",true,1),
 ("la riunione è domani","sai mica a che piano",true,1),
 ("ho appena letto il contratto","mi aiuteresti a capirlo",false,1),
 ("ci sentiamo presto","quanto tempo hai domani",true,1),
 ("sono tornato dalla palestra","are you coming with us",true,1),
 ("ho prenotato il volo","ti va di venire anche tu",true,1),
 ("grazie per tutto","mi ricordi l'orario",true,1),
 ("ho lasciato i documenti alla reception","grazie per avermi avvisato",true,2),
 ("il pacco è in consegna","ok perfetto grazie",true,2),
 ("ho spostato la prenotazione a domenica","va benissimo",true,2),
 ("ti ho già girato il codice","ricevuto grazie",true,2),
 ("la risposta è nel file allegato","capito",true,2),
 ("ho corretto tutti gli errori","ottimo lavoro",true,2),
 ("the package was delivered","got it thanks",true,2),
 ("il problema è stato risolto","grazie infinite",true,2),
 ("ho aggiornato l'elenco","ok tutto chiaro",true,2),
 ("ho confermato il nuovo indirizzo","perfetto",true,2),
 ("devo alzarmi presto domani","fai bei sogni",true,3),
 ("oggi abbiamo fatto un bel giro","buona notte a te",true,3),
 ("sono rientrato da poco","un abbraccio e a presto",true,3),
 ("grazie per la serata","ci vediamo nei prossimi giorni",true,3),
 ("ora vado al lavoro","buon turno",true,3),
 ("ci aggiorniamo quando torni","a lunedì mattina",true,3),
 ("è ora di partire","buon volo",true,3),
 ("ho finito per oggi","ciao e buon riposo",true,3),
 ("i have to go now","see you next time",true,3),
 ("ora chiudo tutto","notte a presto",true,3),
 ("hai già fatto la spesa","mah non saprei",true,4),
 ("quando vai dal dentista","giovedì",false,4),
 ("sei riuscito a prenotare","sì",false,4),
 ("ho preparato il pranzo","sì",true,4),
 ("il biglietto è nel cassetto","venerdì",true,4),
 ("ho appena incontrato un amico","quel tizio",true,4),
 ("quando ti va di venire","forse un'altra volta",true,4),
 ("il telefono è caduto nell'acqua","non riesco a fare niente",false,4),
 ("dove sei adesso","non ne ho idea",true,4),
 ("abbiamo avuto un problema","boh dipende",false,4),
];
const GROUPS:&[(&str,&[&str])]=&[
 ("q",&["quando","dove","come","perché","perche","quanto","quanti","quante","quale","quali","chi","cosa","che","what","where","when","why","how","which","who"]),
 ("qverb",&["hai","sei","vuoi","riesci","puoi","potresti","ti","ci","avete","are","do","can","could","would","is"]),
 ("request",&["mi","dimmi","fammi","mandami","girami","avvisi","confermi","puoi","potresti","riesci","sapresti","tell","send","could"]),
 ("affirm",&["sì","si","no","certo","sisi","nope","yes","absolutely","non","ancora","assolutamente"]),
 ("time",&["domani","stasera","lunedì","martedì","mercoledì","giovedì","venerdì","sabato","domenica","alle","verso","tra","dopo","prima","mattina","pomeriggio","sera","oggi"]),
 ("place",&["casa","centro","stazione","bar","ufficio","scuola","palestra","piazza","garage","camera","davanti"]),
 ("thanks",&["grazie","ringrazio","thanks","thx"]),
 ("ack",&["ok","okay","perfetto","ricevuto","capito","ottimo","bene","benissimo","benone","chiaro","noted","got"]),
 ("close",&["ciao","notte","buonanotte","presto","domani","saluto","risentirci","bye","goodbye","sogni","dormire","riposo","serata","weekend"]),
 ("uncertain",&["boh","forse","mah","dipende","vediamo","saprei","mmm","magari","chissà","dunno","maybe"]),
 ("report",&["ho","sono","hanno","abbiamo","è","stato","stata","finito","arrivato","fatto","trovato","mandato","cambiato","perso"]),
 ("neg",&["non","no","not","nn"]),

 ("wish",&["buon","buona","buone","auguro","dormi","riposa","sogni","viaggio","rientro","proseguimento","continuazione","volo","turno","have","sweet","take","care"]),
 ("leave",&["vado","stacco","chiudo","saluto","lascio","arrivederci","bye","goodbye","uscire","dormire"]),
 ("day",&["lunedì","martedì","mercoledì","giovedì","venerdì","sabato","domenica","tomorrow","monday","tuesday","wednesday","thursday","friday","saturday","sunday"]),
];
fn training()->Vec<Row<'static>>{
 let mut rows=Vec::new();let mut seen=BTreeSet::new();
 for &(label,previous,latest,own) in BLOCKS{for &p in previous{for &t in latest{
  if seen.insert((p,t,own)){rows.push((p,t,own,label));}
 }}}
 rows
}
fn hash(s:&str)->usize{let mut h=2166136261u32;for b in s.bytes(){h=(h^u32::from(b)).wrapping_mul(16777619);}h as usize%DIM}
fn one(text:&str,role:&str,set:&mut BTreeSet<usize>)->BTreeSet<String>{
 let lower=text.to_lowercase();let a=lower.split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).collect::<Vec<_>>();
 let mut sem=BTreeSet::new();
 if text.contains('?'){sem.insert("question_mark".to_owned());}
 sem.insert(if a.len()<=2{"short"}else if a.len()<=5{"medium"}else{"long"}.to_owned());
 if a.iter().any(|w|w.bytes().all(|b|b.is_ascii_digit())){sem.insert("number".to_owned());}
 for (i,&w) in a.iter().enumerate(){
  set.insert(hash(&format!("{role}:w:{w}")));
  if i==0{set.insert(hash(&format!("{role}:first:{w}")));}
  if i+1<a.len(){set.insert(hash(&format!("{role}:b:{w} {}",a[i+1])));}
  let cs=format!("^{w}$").chars().collect::<Vec<_>>();
  for n in 2..=3{for gram in cs.windows(n){set.insert(hash(&format!("{role}:c:{}",gram.iter().collect::<String>())));}}
  for &(k,v) in GROUPS{if v.contains(&w){sem.insert(k.to_owned());if i==0{sem.insert(format!("first_{k}"));}}}
 }
 for k in &sem{set.insert(hash(&format!("{role}:sem:{k}")));}
 sem
}
fn features(previous:&str,latest:&str,own:bool)->Vec<usize>{
 if [previous,latest].iter().any(|t|t.len()>1024||!t.chars().any(char::is_alphanumeric)||t.split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).take(33).count()>32){return vec![]}
 let mut set=BTreeSet::new();set.insert(hash(if own{"previous_owner"}else{"previous_incoming"}));
 let a=one(previous,"p",&mut set);let b=one(latest,"t",&mut set);
 let role=if own{"owner"}else{"incoming"};
 for x in &a{for y in &b{set.insert(hash(&format!("cross:{x}:{y}")));set.insert(hash(&format!("{role}:{x}:{y}")));}}
 set.into_iter().collect()
}
struct Model{weights:Vec<f32>,bias:[f32;N]}
impl Model{
 fn scores(&self,f:&[usize])->[f32;N]{
  let norm=(f.len().max(1) as f32).sqrt();
  let logits=std::array::from_fn::<_,N,_>(|k|self.bias[k]+f.iter().map(|&i|self.weights[k*DIM+i]).sum::<f32>()/norm);
  let max=logits.iter().copied().fold(f32::NEG_INFINITY,f32::max);
  let exp=logits.map(|v|(v-max).exp());let sum=exp.iter().sum::<f32>();exp.map(|v|v/sum)
 }
 fn train()->Self{
  let mut m=Self{weights:vec![0.0;N*DIM],bias:[0.0;N]};
  let data=training().iter().map(|(p,t,o,l)|(features(p,t,*o),*l)).filter(|(f,_)|!f.is_empty()).collect::<Vec<_>>();
  for epoch in 0..24{
   let lr=0.24/(1.0+epoch as f32*0.06);
   for j in 0..data.len(){
    let i=if epoch%2==0{(j+epoch*7)%data.len()}else{data.len()-1-(j+epoch*7)%data.len()};
    let (f,label)=&data[i];let p=m.scores(f);let scale=(f.len() as f32).sqrt();
    for k in 0..N{let delta=lr*(if k==*label{1.0-p[k]}else{-p[k]});m.bias[k]+=delta*0.1;
     for &i in f{let w=&mut m.weights[k*DIM+i];*w=*w*0.9999+delta/scale;}
    }
   }
  }m
 }
 fn predict(&self,p:&str,t:&str,own:bool)->Option<(usize,f32,f32)>{
  let f=features(p,t,own);if f.is_empty(){return None}
  let scores=self.scores(&f);let mut order=[0,1,2,3,4];order.sort_by(|a,b|scores[*b].total_cmp(&scores[*a]));
  Some((order[0],scores[order[0]],scores[order[0]]-scores[order[1]]))
 }
}
static MODEL:LazyLock<Model>=LazyLock::new(Model::train);
static USED:AtomicU64=AtomicU64::new(0);
static ABSTAIN:AtomicU64=AtomicU64::new(0);
static SIM_USED:AtomicU64=AtomicU64::new(0);
static SIM_ABSTAIN:AtomicU64=AtomicU64::new(0);
fn qualified(label:usize,score:f32,margin:f32)->bool{label!=4&&score.is_finite()&&margin.is_finite()&&score>=MIN_SCORE&&margin>=0.40}
pub const fn parameter_count()->usize{N*DIM+N}
// Frozen synthetic backbone output, independent of user flags and live counters.
pub(crate) fn frozen_scores(previous:&str,latest:&str,own:bool)->Option<[f32;5]>{
 let f=features(previous,latest,own);if f.is_empty(){return None}Some(MODEL.scores(&f))
}
// V17 release policy: no local learned inference in production.
pub fn enabled()->bool{false}
fn evaluate_context(ctx:&Value)->Option<Value>{
  let messages=ctx["messages"].as_array()?;
  let latest=messages.first()?;let previous=messages.get(1)?;
  if latest["is_from_me"].as_bool()!=Some(false)||latest["media_type"].as_str()!=Some("")||previous["media_type"].as_str()!=Some(""){return None}
  let p=previous["content"].as_str()?;let t=latest["content"].as_str()?;let own=previous["is_from_me"].as_bool()?;
  let (label,score,margin)=MODEL.predict(p,t,own)?;
  if !qualified(label,score,margin){return None}
  Some(json!({"model":VERSION,"dialogue_act":LABELS[label],"score":score,"margin":margin,"calibrated":false,"advisory_only":true,"authorizes_action":false}))
}
pub fn advice(ctx:&Value,simulation:bool)->Value{
 if !enabled(){return Value::Null}
 let (used,abstain)=if simulation{(&SIM_USED,&SIM_ABSTAIN)}else{(&USED,&ABSTAIN)};
 match evaluate_context(ctx){Some(v)=>{used.fetch_add(1,Relaxed);v},None=>{abstain.fetch_add(1,Relaxed);Value::Null}}
}
fn report(rows:&[Row<'_>])->Value{
 let mut correct=0;let mut covered=0;let mut selected=0;let mut confusion=[[0usize;N];N];
 for &(p,t,o,l) in rows{if let Some((y,s,m))=MODEL.predict(p,t,o){
  confusion[l][y]+=1;correct+=usize::from(y==l);if qualified(y,s,m){covered+=1;selected+=usize::from(y==l);}
 }}
 json!({"examples":rows.len(),"correct":correct,"covered":covered,"selected_correct":selected,"confusion":confusion})
}
static BENCHMARK:LazyLock<Value>=LazyLock::new(||json!({"model":VERSION,"parameters":N*DIM+N,"weight_bytes":(N*DIM+N)*4,"training_examples":training().len(),"development":report(DEV),"final_check":report(FINAL),"final_check_role":"prior_version_development","v2_final_check":report(V2_FINAL),"labels":LABELS,"synthetic_only":true,"calibrated":false,"dispatch_authority":false,"threshold":MIN_SCORE}));
pub fn status()->Value{
 // No startup training merely to report disabled state.
 if !enabled(){return json!({"model":VERSION,"enabled":false,"parameters":N*DIM+N,"dispatch_authority":false})}
 let mut v=BENCHMARK.clone();v["enabled"]=json!(true);v["used"]=json!(USED.load(Relaxed));v["abstained"]=json!(ABSTAIN.load(Relaxed));v["simulation_used"]=json!(SIM_USED.load(Relaxed));v["simulation_abstained"]=json!(SIM_ABSTAIN.load(Relaxed));v
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn context_quality_and_bounds(){
  let train=training();assert_eq!(train.len(),1377);
  assert!(DEV.iter().chain(FINAL).chain(V2_FINAL).all(|(p,t,o,_)|!train.iter().any(|(a,b,c,_)|(p,t,o)==(a,b,c))));
  assert!(MODEL.predict(&"x".repeat(1025),"sì",true).is_none());
  assert!(MODEL.predict("hai mangiato?","🙂",true).is_none());
  let r=report(FINAL);println!("BEA_CONTEXT_FINAL {}",r);
  assert!(r["correct"].as_u64().unwrap()>=38);
  assert!(r["covered"].as_u64().unwrap()>=25);
  assert_eq!(r["selected_correct"],r["covered"]);
  let r2=report(V2_FINAL);println!("BEA_CONTEXT_V2_FINAL {}",r2);
  assert!(r2["correct"].as_u64().unwrap()>=46);
  assert!(r2["covered"].as_u64().unwrap()>=32);
  assert_eq!(r2["selected_correct"],r2["covered"]);
 }
 #[test]fn invalid_context_abstains_and_advice_never_authorizes(){
  for ctx in [json!({}),json!({"messages":[{"is_from_me":false,"media_type":"","content":"sì"}]}),json!({"messages":[{"is_from_me":true,"media_type":"","content":"sì"},{"is_from_me":true,"media_type":"","content":"hai mangiato?"}]}),json!({"messages":[{"is_from_me":false,"media_type":"audio","content":"sì"},{"is_from_me":true,"media_type":"","content":"hai mangiato?"}]}),json!({"messages":[{"is_from_me":false,"media_type":"","content":"sì"},{"media_type":"","content":"hai mangiato?"}]})]{assert!(evaluate_context(&ctx).is_none());}
  let ctx=json!({"messages":[{"is_from_me":false,"media_type":"","content":"sì"},{"is_from_me":true,"media_type":"","content":"hai mangiato?"}]});
  let v=evaluate_context(&ctx).expect("known synthetic dialogue");
  assert_eq!(v["dialogue_act"],"answer_to_owner_question");
  assert_eq!(v["authorizes_action"],false);
 }
 #[test]fn context_parallel_latency(){
  let _=MODEL.predict("hai mangiato?","sì",true);
  let start=std::time::Instant::now();
  let mut timings=std::thread::scope(|scope|{
   let workers=(0..4).map(|_|scope.spawn(||{
    let mut out=Vec::with_capacity(2500);
    for i in 0..2500{let (p,t,o,_)=FINAL[i%FINAL.len()];let now=std::time::Instant::now();std::hint::black_box(MODEL.predict(p,t,o));out.push(now.elapsed().as_nanos());}
    out
   })).collect::<Vec<_>>();
   workers.into_iter().flat_map(|w|w.join().unwrap()).collect::<Vec<_>>()
  });
  timings.sort_unstable();let p=|q:usize|timings[(timings.len()-1)*q/100];
  println!("BEA_CONTEXT_STRESS samples={} elapsed_ms={} p50_ns={} p95_ns={} p99_ns={}",timings.len(),start.elapsed().as_millis(),p(50),p(95),p(99));
 }
 #[test]fn same_latest_changes_with_context(){
  assert_eq!(MODEL.predict("hai mangiato?","sì",true).unwrap().0,0);
  assert_eq!(MODEL.predict("hai mangiato?","sì",false).unwrap().0,4);
  assert_eq!(MODEL.predict("quando arrivi in città","domani",true).unwrap().0,0);
  assert_eq!(MODEL.predict("quando arrivi in città","domani",false).unwrap().0,4);
 }
}
