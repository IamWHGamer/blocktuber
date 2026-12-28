//! Envio Spout2: uma textura Direct3D 11 compartilhada, anunciada em memória compartilhada
//! no mesmo formato do SDK oficial (SpoutSenderNames / SharedTextureInfo).
//! Os quadros já chegam da placa em BGRA, de cima para baixo: vão direto para a textura.
use super::Frame;
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIResource;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Registry::{RegGetValueA, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::Threading::{CreateMutexA, ReleaseMutex, WaitForSingleObject};

const NAME: &str = "BlockTuber";
const NAME_LEN: usize = 256;

/// Bloco de memória compartilhada protegido por "<nome>_mutex", como no SDK.
struct Shared {
    map: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    mutex: HANDLE,
    size: usize,
}

fn c(text: &str) -> Vec<u8> {
    let mut v = text.as_bytes().to_vec();
    v.push(0);
    v
}

impl Shared {
    fn open(name: &str, size: usize) -> windows::core::Result<Self> {
        unsafe {
            let n = c(name);
            let map = CreateFileMappingA(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size as u32, PCSTR(n.as_ptr()))?;
            let view = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, 0);
            if view.Value.is_null() {
                let e = windows::core::Error::from_thread();
                let _ = CloseHandle(map);
                return Err(e);
            }
            // o bloco pode já existir com outro tamanho (criado por outro programa)
            let mut info = MEMORY_BASIC_INFORMATION::default();
            VirtualQuery(Some(view.Value), &mut info, size_of::<MEMORY_BASIC_INFORMATION>());
            let m = c(&format!("{name}_mutex"));
            let mutex = CreateMutexA(None, false, PCSTR(m.as_ptr()))?;
            Ok(Self { map, view, mutex, size: info.RegionSize })
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut [u8]) -> R) -> R {
        unsafe {
            WaitForSingleObject(self.mutex, 100);
            let r = f(std::slice::from_raw_parts_mut(self.view.Value.cast(), self.size));
            let _ = ReleaseMutex(self.mutex);
            r
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.map);
            let _ = CloseHandle(self.mutex);
        }
    }
}

fn max_senders() -> usize {
    let mut value = 0u32;
    let mut len = 4u32;
    let ok = unsafe {
        RegGetValueA(HKEY_CURRENT_USER, s!("Software\\Leading Edge\\Spout"), s!("MaxSenders"), RRF_RT_REG_DWORD, None, Some((&mut value as *mut u32).cast()), Some(&mut len))
    };
    if ok.is_ok() && value > 0 { value as usize } else { 64 }
}

/// Acrescenta ou retira um nome da lista de emissores (nomes de 256 bytes, ordenados).
fn edit_names(list: &Shared, add: bool) {
    list.with(|buf| {
        let mut names: Vec<Vec<u8>> = buf
            .chunks_exact(NAME_LEN)
            .map(|slot| slot.iter().copied().take_while(|&b| b != 0).collect::<Vec<u8>>())
            .take_while(|n| !n.is_empty())
            .filter(|n| n != NAME.as_bytes())
            .collect();
        if add {
            names.push(NAME.as_bytes().to_vec());
            names.sort();
        }
        let mut slots = buf.chunks_exact_mut(NAME_LEN);
        for (name, slot) in names.iter().zip(&mut slots) {
            slot.fill(0);
            let n = name.len().min(NAME_LEN - 1);
            slot[..n].copy_from_slice(&name[..n]);
        }
        if let Some(end) = slots.next() {
            end.fill(0);
        }
    });
}

pub struct Sender {
    pub width: u32,
    pub height: u32,
    context: ID3D11DeviceContext,
    texture: ID3D11Texture2D,
    access: HANDLE,
    names: Shared,
    _info: Shared,
    _active: Shared,
    _device: ID3D11Device,
}

impl Sender {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let fail = |what: &str, e: windows::core::Error| format!("Spout: {what} ({e})");
        unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))
                .map_err(|e| fail("sem Direct3D 11", e))?;
            let (device, context) = (device.ok_or("Spout: sem dispositivo")?, context.ok_or("Spout: sem contexto")?);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
            };
            let mut texture = None;
            device.CreateTexture2D(&desc, None, Some(&mut texture)).map_err(|e| fail("não criou a textura", e))?;
            let texture = texture.ok_or("Spout: sem textura")?;
            let handle = texture.cast::<IDXGIResource>().and_then(|r| r.GetSharedHandle()).map_err(|e| fail("não compartilhou a textura", e))?;

            let access_name = c(&format!("{NAME}_SpoutAccessMutex"));
            let access = CreateMutexA(None, false, PCSTR(access_name.as_ptr())).map_err(|e| fail("mutex", e))?;

            // informações do emissor: 280 bytes
            let info = Shared::open(NAME, 280).map_err(|e| fail("memória do emissor", e))?;
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            info.with(|b| {
                b[..280].fill(0);
                for (i, v) in [handle.0 as usize as u32, width, height, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32, 0].into_iter().enumerate() {
                    b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                let n = exe.len().min(255);
                b[20..20 + n].copy_from_slice(&exe.as_bytes()[..n]);
            });
            let names = Shared::open("SpoutSenderNames", max_senders() * NAME_LEN).map_err(|e| fail("lista de emissores", e))?;
            edit_names(&names, true);
            let active = Shared::open("ActiveSenderName", NAME_LEN).map_err(|e| fail("emissor ativo", e))?;
            active.with(|b| {
                // só assume o posto se ninguém estiver nele
                if b[0] == 0 {
                    b[..NAME.len()].copy_from_slice(NAME.as_bytes());
                }
            });
            Ok(Self { width, height, context, texture, access, names, _info: info, _active: active, _device: device })
        }
    }

    pub fn send(&mut self, frame: &Frame) -> Result<(), String> {
        unsafe {
            WaitForSingleObject(self.access, 67);
            self.context.UpdateSubresource(&self.texture, 0, None, frame.pixels.as_ptr().cast(), frame.stride, 0);
            self.context.Flush();
            let _ = ReleaseMutex(self.access);
        }
        Ok(())
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        edit_names(&self.names, false);
        unsafe {
            let _ = CloseHandle(self.access);
        }
    }
}
