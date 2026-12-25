// These are the bundled listings example's results. No visitor data is queried.
const controls = document.querySelector('.controls')
const reason = document.querySelector('#reason')
function showResults() {
  const outreach = controls.querySelector('input[name="purpose"]:checked').value === 'outreach'
  const allowed = outreach && reason.checked
  for (const cell of document.querySelectorAll('[data-phone]')) {
    cell.textContent = allowed ? cell.dataset.phone : 'NULL'
  }
  document.querySelector('.verdict').textContent = !outreach
    ? 'Listing maintenance has no permission to read phone numbers.'
    : allowed
      ? 'Outreach can read phone numbers with a justification. Onto audits the read.'
      : 'Phone numbers are identifiers. Supply a justification to reveal them.'
}
controls.addEventListener('change', showResults)
showResults()

const copy = document.querySelector('#copy')
copy.addEventListener('click', async () => {
  const commands = document.querySelector('#commands')
  try {
    await navigator.clipboard.writeText(commands.textContent)
    copy.textContent = 'Copied'
  } catch {
    window.getSelection().selectAllChildren(commands)
    copy.textContent = 'Selected'
  }
  setTimeout(() => {
    copy.textContent = 'Copy'
  }, 2200)
})
