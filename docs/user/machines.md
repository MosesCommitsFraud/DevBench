# Machines

Add a server you own, such as a home server that sleeps until you need it, and DevBench can wake it, show whether it is up, and start or stop the virtual machines (VMs) it runs. If you allow it, agents can do the same and run commands on the server and inside its VMs, for example to test in a Windows VM and take screenshots of it.

DevBench reaches every machine over SSH from the environment you add it to. Nothing runs on the server except the commands DevBench sends over SSH.

## Add a machine

Open **Settings → Machines** and choose **Add machine**.

- **SSH target**: an alias from your SSH config or `user@host`, for example `admin@192.0.2.10`. Under **SSH options** you can set a port, an identity file and a jump host.
- **Wake-on-LAN**: the MAC address of the server's network card, for example `00:00:5E:00:53:01`. The broadcast address defaults to `255.255.255.255` and the port to 9; set the broadcast address of the server's network (such as `192.0.2.255`) if your router does not pass the default.
- **libvirt URI**: defaults to `qemu:///system`.
- **Virtual machines**: one entry per VM, with a name and its libvirt domain name (what `virsh list --all` shows). Choose **Windows guest** or **Linux guest** and enter the guest's address to let commands run inside it.

Choose **Test connection** to check the SSH login, the server's status and libvirt before you save.

## Prepare the server

DevBench logs in without a password prompt, so the server needs:

1. **SSH key access.** Copy your public key to the server (`ssh-copy-id user@host`) and connect once from a terminal on the machine running the environment to accept the host key. DevBench never accepts host keys for you.
2. **libvirt without sudo.** Add your user to the `libvirt` group (`sudo usermod -aG libvirt $USER`, then log in again) and check that `virsh -c qemu:///system list --all` works over SSH.
3. **Wake-on-LAN**, if you want to wake it: turn it on in the server's firmware (BIOS/UEFI) and on its network card, for example with `sudo ethtool -s <interface> wol g` and a NetworkManager or systemd setting that keeps it after a reboot. The magic packet is sent from the machine running the environment, so that machine must be on the same network as the server.

## Windows and Linux guests

To run commands inside a VM, the guest needs its own SSH server and an address the server can reach:

- **Windows**: install and start OpenSSH Server (**Settings → System → Optional features**, then `Start-Service sshd` and `Set-Service sshd -StartupType Automatic`), and put your public key in the user's `.ssh\authorized_keys` (for administrators, `C:\ProgramData\ssh\administrators_authorized_keys`). Commands run in `cmd.exe`; wrap PowerShell as `powershell -NoProfile -Command "..."`.
- **Linux**: install `openssh-server` and add your key as on the server.

DevBench connects to the guest through the server (the server acts as the jump host), so the guest does not need to be reachable from your computer directly. Accept the guest's host key once from a terminal, for example `ssh -J user@host tester@192.0.2.20`.

Screenshots come from libvirt (`virsh screenshot`) and need no setup inside the guest.

## Status and quick actions

Once a machine is set up, the sidebar footer shows a **Machines** button. It lists each machine as **Online**, **Asleep** (does not answer and can be woken), **Offline** or **Connection failed**, with **Wake** while it sleeps, and each VM's state with **Start** or **Shut down**. Refresh to check every machine again.

## Agent access

Every machine has three switches under **Agent access**, all off by default:

| Switch                  | Lets agents                                                                                |
| ----------------------- | ------------------------------------------------------------------------------------------ |
| **See it**              | List it, read its status and its VMs' states, and take screenshots of its VMs.             |
| **Run commands**        | Run shell commands on the server and inside its VMs, as the SSH user you configured.       |
| **Power it on and off** | Wake it and start its VMs. You approve every VM shutdown, reboot and force off in the app. |

Agents get the machine tools (`machine_list`, `machine_status`, `machine_wake`, `machine_exec`, `vm_list`, `vm_action`, `vm_screenshot`) in their next session once any machine allows anything. Each call is checked against that machine's switches when it runs, and appears in the thread's activity like any other tool call.

**Run commands** gives an agent a shell on the server with the SSH user's rights. Use a user without sudo, or one limited to what you want agents to do.

Watching a VM's screen live and driving it with mouse and keyboard is not available yet.
