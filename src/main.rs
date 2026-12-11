use std::sync::{Arc, RwLock};
use axum::{
    extract::State,
    routing::get,
    routing::post,
    Router,
};
use honest_detection::experiment::{run_seeds};
use honest_detection::{Mode, Params};
use honest_detection::ledger::{Ledger, Reputation};


#[derive(Debug, Clone)]
pub struct Result {
    mode: Mode,
    violated_rate:f64,
    report_false_rate:f64,
    mean_harms:f64,
}

pub struct LedgerState {
    pub ledger: Ledger,
    pub params: Params
}

impl LedgerState  {
    pub fn new(ledger: Ledger, params: Params) -> Arc<RwLock<Self>>{
        Arc::new(
            RwLock::new(LedgerState{ledger:ledger, params:params}))
    }
}

#[tokio::main]
async fn main()  {
    let modes:[Mode;3] = [Mode::None, Mode::Immediate, Mode::Retro];
    let mut results:Vec<Result> = Vec::new();
    let params = Params::default();
    let mut all_reputations:Vec<Vec<Reputation>> = Vec::new();
    let mut ledger_retro_zero = Ledger::new();
    for mode in modes {
        let (violated_vec,report_false_vec, harms_vec, ledgers) = run_seeds(&mode); 
        let sample_num = violated_vec.len();
        let violated_rate = violated_vec.iter().sum::<f64>() / sample_num as f64;
        let report_false_rate = report_false_vec.iter().sum::<f64>() / sample_num as f64;
        let mean_harms = harms_vec.iter().sum::<f64>() / sample_num as f64;
        let mut reputations:Vec<Reputation> = Vec::new();
        let result = Result{mode:mode.clone(),
            violated_rate:violated_rate,
            report_false_rate:report_false_rate,
            mean_harms:mean_harms };
        // println!("mode:{:?}, result: {:?}", mode, result);
        results.push(result);
        let mut sum_guilty_ratio = 0.0;
        let mut sum_false_report_count = 0.0;
        for (i, ledger) in ledgers.iter().enumerate() {
            let params = params.clone();
            let mut reputation = Reputation::new(&params);
            reputation.verify(&ledger, &params);
            // 通報された回数が1以上の人だけ、「通報された中で本物だった割合」を出して平均する
            let ratios: Vec<f64> = reputation.guilty_counts.iter()
                .zip(reputation.observed_counts.iter())
                .filter(|(_, observed)| **observed > 0)
                .map(|(guilty, observed)| *guilty as f64 / *observed as f64)
                .collect();
            if !ratios.is_empty() {
                sum_guilty_ratio += ratios.iter().sum::<f64>() / ratios.len() as f64;
            }
            sum_false_report_count += reputation.false_report_counts.iter().map(|x| *x as f64).sum::<f64>() / params.n as f64;
            reputations.push(reputation);
            if mode == Mode::Retro && i== 0{
                ledger_retro_zero = ledger.clone();
            }
            
        }
        // println!("mode:{:?}, mean_guilty_ratio: {:?}", mode, sum_guilty_ratio / sample_num as f64);
        // println!("mode:{:?}, mean_false_report_count: {:?}", mode, sum_false_report_count / sample_num as f64);
        all_reputations.push(reputations);
    }
    let shared_state = LedgerState::new(ledger_retro_zero.clone(), params.clone());
                let app = Router::new()
                        .route("/",get(read_handler))
                        .route("/post",post(write_handler))
                        .with_state(Arc::clone(&shared_state));
                let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
                axum::serve(listener, app).await.unwrap();
}

async fn read_handler(
    State(state):State<Arc<RwLock<LedgerState>>>
) -> String {
    let current_state = state.read().unwrap();
    let events = current_state.ledger.read();
    events.iter().map(|e|e.round.to_string()).collect::<String>().to_string()
}

async fn write_handler(
    State(state):State<Arc<RwLock<LedgerState>>>
) {

}