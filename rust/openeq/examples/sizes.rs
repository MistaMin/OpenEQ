fn main() {
    println!("OpenEQ {}", std::mem::size_of::<openeq::OpenEQ>());
    println!("Engine {}", std::mem::size_of::<openeq::engine::Engine>());
    println!("EqBand {}", std::mem::size_of::<openeq::dsp::eq_band::EqBand>());
    println!("Graph {}", std::mem::size_of::<openeq::dsp::response_model::GraphSnapshot>());
    println!("Shared {}", std::mem::size_of::<openeq::shared::Shared>());
    println!("Request {}", std::mem::size_of::<openeq::dsp::linear_phase::CurveRequest>());
}
