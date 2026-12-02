
итог: процесс стартовал — код 0xC0000005 — STATUS_ACCESS_VIOLATION: обращение по недопустимому адресу

Вызовы консольного слоя, которые сделал заголовок:
  fault!handler-installed ×7
  d3d12_xs!D3D12ConfigureVirtualMemoryX ×1
  xmem!XMemVirtualAlloc ×7
  xmem!host_alloc ×7
  kernel32!GetModuleFileNameA ×7925

журнал и логи: <workspace>\work\launch-1796020989505
