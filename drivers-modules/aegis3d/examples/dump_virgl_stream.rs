//! Dump the exact Virgl streams and resource parameters used by the Aegis3D
//! Virtio-GPU backend, for host-side validation against virglrenderer's vtest
//! server (`scripts/test_virgl_vtest.py`).
//!
//! Run with:
//! `cargo run --example dump_virgl_stream --target x86_64-unknown-linux-gnu`

use aegis3d::shader::ShaderStage;
use aegis3d::tgsi::{self, File, Program};
use aegis3d::virgl::{
    encode_clear, encode_triangle_batch, CommandStream, HandleAllocator, TriangleBatch,
};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 64;
const TARGET_RESOURCE: u32 = 1;
const VERTEX_RESOURCE: u32 = 2;
const TARGET_FORMAT: u32 = aegis3d::virgl::pipe::format::B8G8R8A8_UNORM;

fn print_stream(label: &str, stream: &CommandStream) {
    print!("{label}");
    for word in stream.words() {
        print!(" {word:08x}");
    }
    println!();
}

/// Vertex shader for float attributes: pass position/color/uv through.
fn float_vertex() -> Program {
    let mut program = Program::new(ShaderStage::Vertex);
    for index in 0..3u32 {
        program.declaration("IN", index, index, None, None).unwrap();
    }
    program
        .declaration("OUT", 0, 0, Some((tgsi::semantic::POSITION, 0)), None)
        .unwrap();
    program
        .declaration("OUT", 1, 1, Some((tgsi::semantic::GENERIC, 0)), None)
        .unwrap();
    program
        .declaration("OUT", 2, 2, Some((tgsi::semantic::GENERIC, 1)), None)
        .unwrap();
    for index in 0..3u32 {
        program
            .instruction("MOV", Some((File::Output, index, None)), &[tgsi::input(index)], None)
            .unwrap();
    }
    program.end().unwrap();
    program.finish();
    program
}

fn main() {
    // Resource handles are assigned by the host; accept them from the caller
    // so the dumped streams reference the real ids.
    let mut args = std::env::args().skip(1);
    let target_resource: u32 = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(TARGET_RESOURCE);
    let vertex_resource: u32 = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(VERTEX_RESOURCE);
    let float_vertex_resource: u32 = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(vertex_resource);

    println!("WIDTH {WIDTH}");
    println!("HEIGHT {HEIGHT}");
    println!("TARGET_FORMAT {TARGET_FORMAT}");
    println!("TARGET_RESOURCE {target_resource}");
    println!("VERTEX_RESOURCE {vertex_resource}");
    println!("FLOAT_VERTEX_RESOURCE {float_vertex_resource}");

    // Vertex data: three RasterVertex records (position, color, uv) in Q16.16.
    // positions (-1,-1), (3,-1), (-1,3); color red; uv zero.
    let one = 1 << 16;
    let vertices: [i32; 36] = [
        -one, -one, 0, one, one, 0, 0, one, 0, 0, 0, 0, // v0
        3 * one, -one, 0, one, one, 0, 0, one, 0, 0, 0, 0, // v1
        -one, 3 * one, 0, one, one, 0, 0, one, 0, 0, 0, 0, // v2
    ];
    let mut vertex_bytes = String::new();
    for word in vertices {
        vertex_bytes.push_str(&format!("{:08x}", word as u32));
    }
    println!("VERTEX_DATA {vertex_bytes}");

    // The same vertices as floats, for the float-attribute pipeline.
    let mut float_bytes = String::new();
    for word in vertices {
        let value = word as f32 / (1u32 << 16) as f32;
        float_bytes.push_str(&format!("{:08x}", value.to_bits()));
    }
    println!("VERTEX_DATA_FLOAT {float_bytes}");

    let mut stream = CommandStream::new();
    let mut handles = HandleAllocator::new();
    encode_clear(
        &mut stream,
        &mut handles,
        target_resource,
        TARGET_FORMAT,
        WIDTH,
        HEIGHT,
        [0.0, 0.0, 1.0, 1.0],
    )
    .unwrap();
    print_stream("STREAM_CLEAR", &stream);

    let vertex = tgsi::default_vertex().unwrap();
    let fragment = tgsi::default_fragment(false).unwrap();
    let mut stream = CommandStream::new();
    let mut handles = HandleAllocator::new();
    encode_triangle_batch(
        &mut stream,
        &mut handles,
        &TriangleBatch {
            target_resource,
            target_format: TARGET_FORMAT,
            width: WIDTH,
            height: HEIGHT,
            vertex_resource,
            vertex_stride: 48,
            vertex_offset: 0,
            vertex_count: 3,
            vertex_format: aegis3d::virgl::pipe::format::R32G32B32A32_SINT,
            vertex_shader: vertex.bytes(),
            fragment_shader: fragment.bytes(),
            clear_color: None,
            sampler: None,
        },
    )
    .unwrap();
    print_stream("STREAM_TRIANGLE", &stream);

    let vertex = float_vertex();
    let mut stream = CommandStream::new();
    let mut handles = HandleAllocator::new();
    encode_triangle_batch(
        &mut stream,
        &mut handles,
        &TriangleBatch {
            target_resource,
            target_format: TARGET_FORMAT,
            width: WIDTH,
            height: HEIGHT,
            vertex_resource: float_vertex_resource,
            vertex_stride: 48,
            vertex_offset: 0,
            vertex_count: 3,
            vertex_format: aegis3d::virgl::pipe::format::R32G32B32A32_FLOAT,
            vertex_shader: vertex.bytes(),
            fragment_shader: fragment.bytes(),
            clear_color: None,
            sampler: None,
        },
    )
    .unwrap();
    print_stream("STREAM_TRIANGLE_FLOAT", &stream);
}
