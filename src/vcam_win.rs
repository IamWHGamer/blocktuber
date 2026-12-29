//! Lado que envia do Unity Capture (mesmo protocolo do shared.inl) e a instalação do filtro.
use windows::core::{s, w, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingA, UnmapViewOfFile, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS};
use windows::Win32::System::Registry::{RegGetValueA, HKEY_CLASSES_ROOT, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{CreateEventA, OpenEventA, OpenMutexW, ReleaseMutex, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// largura, altura, etc. antes dos pixels (8 inteiros de 32 bits)
const HEADER: usize = 32;

/// A conexão se completa aos poucos, dos dois lados: o filtro cria o mutex quando um programa
/// abre a câmera, nós criamos o aviso "quero quadro", e só então ele cria o resto.
/// Por isso o que já abriu fica guardado: fechar o aviso faria o filtro nunca terminar.
#[derive(Default)]
pub struct Sender {
    mutex: Option<HANDLE>,
    want: Option<HANDLE>,
    sent: Option<HANDLE>,
    map: Option<HANDLE>,
    view: Option<MEMORY_MAPPED_VIEW_ADDRESS>,
}

impl Sender {
    /// Tenta o que ainda falta; true quando dá para mandar quadros.
    pub fn connect(&mut self) -> bool {
        unsafe {
            if self.mutex.is_none() {
                self.mutex = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("UnityCapture_Mutx")).ok();
            }
            if self.mutex.is_none() {
                return false;
            }
            if self.want.is_none() {
                self.want = CreateEventA(None, false, false, s!("UnityCapture_Want")).ok();
            }
            if self.sent.is_none() {
                self.sent = OpenEventA(EVENT_MODIFY_STATE, false, s!("UnityCapture_Sent")).ok();
            }
            if self.map.is_none() {
                self.map = OpenFileMappingA(FILE_MAP_WRITE.0, false, s!("UnityCapture_Data")).ok();
            }
            if let (None, Some(map)) = (self.view, self.map) {
                let view = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, 0);
                self.view = (!view.Value.is_null()).then_some(view);
            }
        }
        self.want.is_some() && self.sent.is_some() && self.view.is_some()
    }

    /// `rgba` de baixo para cima, sem sobra nas linhas.
    pub fn send(&self, width: u32, height: u32, rgba: &[u8]) -> bool {
        let (Some(mutex), Some(want), Some(sent), Some(view)) = (self.mutex, self.want, self.sent, self.view) else { return true };
        unsafe {
            // 0x80 = o programa que segurava o cadeado fechou; o cadeado passa a ser nosso
            let got = WaitForSingleObject(mutex, 100).0;
            if got != 0 && got != 0x80 {
                return true;
            }
            let base = view.Value.cast::<u8>();
            let max = base.cast::<u32>().read() as usize;
            let fits = rgba.len() <= max;
            if fits {
                // largura, altura, passo em pixels, formato 8 bits, redimensionar, sem espelho, 1 s de espera
                let header: [i32; 7] = [width as i32, height as i32, width as i32, 0, 1, 0, 1000];
                std::ptr::copy_nonoverlapping(header.as_ptr(), base.add(4).cast::<i32>(), header.len());
                std::ptr::copy_nonoverlapping(rgba.as_ptr(), base.add(HEADER), rgba.len());
            }
            let _ = ReleaseMutex(mutex);
            if fits {
                let _ = SetEvent(sent);
                let _ = WaitForSingleObject(want, 0);
            }
            fits
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        unsafe {
            if let Some(view) = self.view {
                let _ = UnmapViewOfFile(view);
            }
            for h in [self.mutex, self.want, self.sent, self.map].into_iter().flatten() {
                let _ = CloseHandle(h);
            }
        }
    }
}

/// O CLSID é o mesmo de qualquer cópia do Unity Capture, e outros programas também o registram
/// (ou deixam o registro para trás). Só conta como instalada se apontar para o nosso arquivo.
pub fn installed() -> bool {
    let mut buffer = [0u8; 1024];
    let mut len = buffer.len() as u32;
    let found = unsafe {
        RegGetValueA(HKEY_CLASSES_ROOT, s!("CLSID\\{5C2CD55C-92AD-4999-8666-912BD3E70010}\\InprocServer32"), None, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut len)).is_ok()
    };
    if !found {
        return false;
    }
    let path = String::from_utf8_lossy(&buffer[..(len as usize).saturating_sub(1)]).to_lowercase();
    path.starts_with(&target().to_lowercase()) && std::path::Path::new(&path).exists()
}

const DLLS: [(&str, &[u8]); 2] = [
    ("UnityCaptureFilter32.dll", include_bytes!("../assets/camera/UnityCaptureFilter32.dll")),
    ("UnityCaptureFilter64.dll", include_bytes!("../assets/camera/UnityCaptureFilter64.dll")),
];

/// Roda no prompt com permissão de administrador (o Windows pergunta antes).
fn elevated(command: &str) -> Result<(), String> {
    let args = HSTRING::from(format!("/c {command}"));
    let code = unsafe { ShellExecuteW(None, w!("runas"), w!("cmd.exe"), &args, None, SW_HIDE) };
    if code.0 as usize > 32 { Ok(()) } else { Err("A permissão de administrador não foi dada.".into()) }
}

fn target() -> String {
    format!("{}\\BlockTuberCam", std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into()))
}

pub fn install() -> Result<(), String> {
    let temp = crate::config::home().join("camera");
    std::fs::create_dir_all(&temp).map_err(|e| e.to_string())?;
    let dir = target();
    let mut command = format!("mkdir \"{dir}\" 2>nul");
    for (name, bytes) in DLLS {
        let from = temp.join(name);
        std::fs::write(&from, bytes).map_err(|e| e.to_string())?;
        command += &format!(" & copy /y \"{}\" \"{dir}\\{name}\" >nul", from.display());
    }
    for (name, _) in DLLS {
        command += &format!(" & regsvr32 /s \"{dir}\\{name}\" \"/i:UnityCaptureName=BlockTuber\"");
    }
    elevated(&command)
}

pub fn uninstall() -> Result<(), String> {
    let dir = target();
    let command = DLLS.iter().map(|(name, _)| format!("regsvr32 /s /u \"{dir}\\{name}\"")).collect::<Vec<_>>().join(" & ");
    elevated(&command)
}
