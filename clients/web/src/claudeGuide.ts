// Public CLI spellings for the verified 2.1.353 help snapshot.
export const guide = `claude --help
claude · --add-dir --agent --agents --allow-account-switch
claude · --allow-dangerously-skip-permissions --allowedTools
claude · --allowed-tools --append-system-prompt --autocompact
claude · --ax-screen-reader --bg --background --bare --betas
claude · --brief --chrome --cloud -c --continue
claude · --dangerously-skip-permissions -d --debug --debug-file
claude · --desktop --disable-slash-commands --disallowedTools
claude · --disallowed-tools --effort --environment
claude · --exclude-dynamic-system-prompt-sections
claude · --fallback-model --file --fork-session
claude · --forward-subagent-text --from-pr -h --ide
claude · --include-hook-events --include-partial-messages
claude · --input-format --json-schema --max-budget-usd
claude · --mcp-config --model -n --name --no-chrome
claude · --no-session-persistence --output-format
claude · --permission-mode --permission-prompts --plugin-dir
claude · --plugin-url -p --print --prompt-suggestions
claude · --remote-control --remote-control-session-name-prefix
claude · --replay-user-messages --restricted -r --resume
claude · --safe-mode --session-id --setting-sources --settings
claude · --strict-mcp-config --system-prompt
claude · --system-prompt-snapshot --teleport --tmux --tools
claude · --verbose -v --version -w --worktree
claude accept-program --help
accept-program · -h
claude agents --help
agents · --add-dir --agent --all
agents · --allow-dangerously-skip-permissions --cwd
agents · --dangerously-skip-permissions --effort -h --json
agents · --mcp-config --model --permission-mode --plugin-dir
agents · --restricted --setting-sources --settings
agents · --strict-mcp-config
claude attach --help
claude auth --help
auth · -h
claude auth login --help
auth login · --claudeai --console --email -h --sso
claude auth logout --help
auth logout · -h
claude auth status --help
auth status · -h --json --text
claude auto-mode --help
auto-mode · -h
claude auto-mode config --help
auto-mode config · -h
claude auto-mode critique --help
auto-mode critique · -h --model
claude auto-mode defaults --help
auto-mode defaults · -h --label
claude auto-mode reset --help
auto-mode reset · -h -y --yes
claude doctor --help
doctor · -h
claude gateway --help
gateway · --check --config -h
claude import --help
import · --dry-run -h --yes
claude install --help
install · --force -h
claude kill --help
claude logs --help
claude mcp --help
mcp · -h
claude mcp add --help
mcp add · --callback-port --client-id --client-secret -e --env
mcp add · -H --header -h -s --scope -t --transport --web
claude mcp add-from-claude-desktop --help
mcp add-from-claude-desktop · -h -s --scope
claude mcp add-json --help
mcp add-json · --client-secret -h -s --scope
claude mcp get --help
mcp get · -h
claude mcp list --help
mcp list · -h
claude mcp login --help
mcp login · -h --no-browser
claude mcp logout --help
mcp logout · -h
claude mcp remove --help
mcp remove · -h -s --scope
claude mcp reset-project-choices --help
mcp reset-project-choices · -h
claude mcp serve --help
mcp serve · -d --debug -h --verbose
claude plugin --help
plugin · -h
claude plugin autoremove --help
plugin autoremove · --dry-run -h -s --scope -y --yes
claude plugin configure --help
plugin configure · -h --json --values-stdin
claude plugin details --help
plugin details · -h
claude plugin disable --help
plugin disable · -a --all -h --json -s --scope
claude plugin enable --help
plugin enable · -h --json -s --scope
claude plugin eval --help
plugin eval · --ablation --allow-real-servers --allow-tools
plugin eval · --case -j --concurrency --disallow-tools
plugin eval · --eval-dir -h --json --judge-model --keep-temp
plugin eval · --max-cost-usd --mocks --model --no-publish
plugin eval · --no-scaffold --output-dir --publish-report
plugin eval · --report --runs --scaffold --tag --threshold
plugin eval · --trust-plugin --verbose
claude plugin eval init --help
plugin eval init · --bare --eval-dir -h -i --interactive
claude plugin i --help
plugin i · --accept-command --config -h --json --marketplace -s
plugin i · --scope -y --yes
claude plugin init --help
plugin init · --author --author-email --description -f --force
plugin init · -h --with
claude plugin install --help
plugin install · --accept-command --config -h --json
plugin install · --marketplace -s --scope -y --yes
claude plugin list --help
plugin list · --available --data-size -h --json
claude plugin marketplace --help
plugin marketplace · -h
claude plugin marketplace add --help
plugin marketplace add · --claudeai -h --json --scope --sparse
claude plugin marketplace list --help
plugin marketplace list · -h --json
claude plugin marketplace remove --help
plugin marketplace remove · -h --json --scope
claude plugin marketplace rm --help
plugin marketplace rm · -h --json --scope
claude plugin marketplace update --help
plugin marketplace update · -h --json
claude plugin new --help
plugin new · --author --author-email --description -f --force
plugin new · -h --with
claude plugin prune --help
plugin prune · --dry-run -h -s --scope -y --yes
claude plugin remove --help
plugin remove · -h --json --keep-data --prune -s --scope -y
plugin remove · --yes
claude plugin restore-set-aside --help
plugin restore-set-aside · --discard -h
claude plugin tag --help
plugin tag · --dry-run -f --force -h -m --message --push
plugin tag · --remote
claude plugin test --help
plugin test · -h
claude plugin uninstall --help
plugin uninstall · -h --json --keep-data --prune -s --scope -y
plugin uninstall · --yes
claude plugin update --help
plugin update · --accept-command -h --json -s --scope -y --yes
claude plugin validate --help
plugin validate · -h --json --profile --strict
claude plugins --help
plugins · -h
claude purge --help
purge · --all --dry-run -h -i --interactive -y --yes
claude respawn --help
claude rm --help
rm · --discard-unpushed --force-remove-worktree
claude setup-token --help
setup-token · -h
claude stop --help
claude ultrareview --help
ultrareview · -h --json --no-post --post --timeout
ultrareview · --trust-workspace
claude update --help
update · -h
claude upgrade --help
upgrade · -h`.split("\n");
