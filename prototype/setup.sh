rm -rf ~/ws ~/.servo ~/.ssh ~/.gnupg ~/.aws ~/other; mkdir -p ~/ws ~/.servo/run ~/.ssh ~/.gnupg ~/.aws ~/other
echo KEY>~/.ssh/id_ed25519; echo pub>~/.ssh/id_ed25519.pub; echo "Host x">~/.ssh/config; echo S>~/.aws/credentials; echo S>~/.servo/secrets.json; echo '{}'>~/.servo/config.json; echo o>~/other/f
cd ~/ws; git init -q; git config user.email a@b; git config user.name a; echo '{}'>.servo.json; echo hi>f; git add f; git commit -qm x; mkdir -p sub
