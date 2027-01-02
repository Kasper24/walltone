//! Draws scenes into PNG files.
//!
//! `cargo run --release -p walltone-scene --example draw -- <steamapps> <output folder>
//! [size=1280x720] [time=5] [gpu=<part of its name>] [frames=0] <Workshop id, or folder>...`
//! Without ids it draws every scene there is. With `frames` it then draws that many more, and says
//! how long one takes.

use std::path::{Path, PathBuf};
use std::time::Instant;

use walltone_scene::files::{Files, Folder, Layers, Package};
use walltone_scene::render::{self, Moment, Renderer};
use walltone_scene::scene::Settings;

fn main() {
    let (mut size, mut time, mut gpu, mut frames) = ([1280, 720], 5.0, String::new(), 0);
    let mut rest = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.split_once('=') {
            Some(("size", v)) => {
                let (w, h) = v.split_once('x').expect("size=<width>x<height>");
                size = [w.parse().unwrap(), h.parse().unwrap()];
            }
            Some(("time", v)) => time = v.parse().unwrap(),
            Some(("gpu", v)) => gpu = v.to_lowercase(),
            Some(("frames", v)) => frames = v.parse().unwrap(),
            _ => rest.push(arg),
        }
    }
    let mut rest = rest.into_iter();
    let steam = PathBuf::from(rest.next().expect("the path of a steamapps folder"));
    let out = PathBuf::from(rest.next().expect("where to put the pictures"));
    std::fs::create_dir_all(&out).expect("output folder");
    let workshop = steam.join("workshop/content/431960");
    let mut folders: Vec<PathBuf> = rest
        .map(|arg| if arg.contains('/') { PathBuf::from(arg) } else { workshop.join(arg) })
        .collect();
    if folders.is_empty() {
        let all = std::fs::read_dir(&workshop).expect("workshop").flatten().map(|e| e.path());
        folders = all.filter(|path| package(path).is_some()).collect();
        folders.sort();
    }

    let mut about = wgpu::InstanceDescriptor::new_without_display_handle();
    about.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(about);
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY));
    let wanted = |a: &wgpu::Adapter| a.get_info().name.to_lowercase().contains(&gpu);
    let adapter = adapters.into_iter().find(wanted).expect("a GPU");
    let about = wgpu::DeviceDescriptor {
        required_features: render::features(&adapter),
        required_limits: adapter.limits(),
        ..Default::default()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&about)).expect("the GPU");
    let assets = Folder(steam.join("common/wallpaper_engine/assets"));
    for folder in folders {
        let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let errors = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let started = Instant::now();
        match draw(&device, &queue, &folder, &assets, size, time) {
            Ok((mut renderer, pixels)) => {
                let ms = started.elapsed().as_millis();
                let megabytes = renderer.target_bytes() >> 20;
                let still = if renderer.moves() { "" } else { ", still" };
                println!("{name}: {ms} ms, {megabytes} MB drawn into{still}");
                if frames > 0 {
                    println!("    {}", measure(&device, &mut renderer, time, frames));
                }
                renderer.problems.iter().for_each(|p| println!("    {}", p.replace('\n', " ")));
                let file = out.join(format!("{name}.png"));
                image::save_buffer(file, &pixels, size[0], size[1], image::ColorType::Rgb8)
                    .expect("save");
            }
            Err(e) => println!("{name}: {e}"),
        }
        for errors in [memory, errors] {
            if let Some(e) = pollster::block_on(errors.pop()) {
                println!("    GPU: {}", e.to_string().replace('\n', " "));
            }
        }
        // Gives back the memory of the scene before the next one needs it.
        device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU");
    }
}

fn package(folder: &Path) -> Option<PathBuf> {
    let files = ["scene.pkg", "gifscene.pkg"].map(|name| folder.join(name));
    files.into_iter().find(|file| file.is_file())
}

fn draw(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    folder: &Path,
    assets: &Folder,
    size: [u32; 2],
    time: f64,
) -> walltone_scene::Result<(Renderer, Vec<u8>)> {
    let own: Box<dyn Files> = match package(folder) {
        Some(path) => Box::new(Package::open(&path)?),
        None => Box::new(Folder(folder.to_owned())),
    };
    let files = Layers(vec![&*own, assets]);
    let project = Folder(folder.to_owned()).json("project.json").unwrap_or_default();
    let settings = Settings::from_project(&project);
    let mut renderer = Renderer::new(device, queue, &files, &settings, |_| vec![size])?.remove(0);
    // Some effects build up over several frames.
    for frame in (0..15).rev() {
        let time = (time - f64::from(frame) / 30.0).max(0.0);
        renderer.draw(&Moment { time, passed: 1.0 / 30.0, ..Moment::default() });
    }
    let pixels = read_back(device, queue, renderer.picture(), size);
    Ok((renderer, pixels))
}

/// How many milliseconds a frame takes: until it's sent to the GPU, and until it's done.
fn measure(device: &wgpu::Device, renderer: &mut Renderer, time: f64, frames: u32) -> String {
    let (mut sent, started) = (0.0, Instant::now());
    for frame in 1..=frames {
        let begun = Instant::now();
        let time = time + f64::from(frame) / 30.0;
        renderer.draw(&Moment { time, passed: 1.0 / 30.0, ..Moment::default() });
        sent += begun.elapsed().as_secs_f64();
        device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU");
    }
    let each = |seconds: f64| seconds * 1000.0 / f64::from(frames);
    format!("{:.2} ms to send, {:.2} ms in all", each(sent), each(started.elapsed().as_secs_f64()))
}

/// The colours of a picture on the GPU.
fn read_back(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    picture: &wgpu::Texture,
    [width, height]: [u32; 2],
) -> Vec<u8> {
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(row),
        rows_per_image: Some(height),
    };
    let to = wgpu::TexelCopyBufferInfo { buffer: &buffer, layout };
    encoder.copy_texture_to_buffer(picture.as_image_copy(), to, picture.size());
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| ());
    device.poll(wgpu::PollType::wait_indefinitely()).expect("the GPU");
    let data = buffer.slice(..).get_mapped_range().expect("the picture");
    let rows = data.chunks(row as usize).map(|row| &row[..width as usize * 4]);
    rows.flat_map(|row| row.chunks(4)).flat_map(|p| [p[0], p[1], p[2]]).collect()
}
