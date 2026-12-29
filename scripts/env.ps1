# Ambiente de build isolado do Mental. Uso:  . .\scripts\env.ps1
if (Test-Path C:\MentalDev) {
  $env:RUSTUP_HOME = 'C:\MentalDev\rustup'
  $env:CARGO_HOME = 'C:\MentalDev\cargo'
  $env:CARGO_TARGET_DIR = 'C:\MentalDev\target'
  $env:Path = "C:\MentalDev\cargo\bin;C:\MentalDev\bin;$env:Path"
}
