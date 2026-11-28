export function write() {
    const result = document.createElement('p');
    result.setAttribute('id', 'module-result');
    result.textContent = `module ${7}`;
    document.body.appendChild(result);
    return result.textContent;
}
