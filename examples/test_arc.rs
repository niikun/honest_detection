use std::sync::{Arc, Mutex, RwLock};
use std::thread;

fn main() {
    let counter = Arc::new(RwLock::new(0));
    let mut handles = vec![];

    for _  in 0..4 {
        let counter = Arc::clone(&counter);
        let handle = thread::spawn(move|| {
            let r = counter.read().unwrap();
            println!("counter_read:{:?}",r);
            drop(r);
            let mut num = counter.write().unwrap();
            *num += 1;
        });
        handles.push(handle);
    }

    for handle in handles {
        handle.join().unwrap();
    }
    println!("result: {}", *counter.read().unwrap());
}