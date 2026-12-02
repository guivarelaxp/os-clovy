// Windows PowerShell 5.1 (powershell.exe) started from PowerShell 7 inherits a
// PSModulePath that lists PowerShell 7's modules first, so it loads module
// builds made for .NET Core (Expand-Archive then failed with "Cannot find an
// overload for ExtractToDirectory"). Without the variable, Windows PowerShell
// rebuilds its own default module path.
export function windowsPowerShellEnv(env = process.env) {
  return Object.fromEntries(
    Object.entries(env).filter(([key]) => key.toLowerCase() !== "psmodulepath"),
  );
}
