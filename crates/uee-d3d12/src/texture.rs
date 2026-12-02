//! Owned RGBA8 textures uploaded once per proof run. The descriptor
//! and default-heap image remain alive until the draw fence has completed.

use super::*;
use std::mem::ManuallyDrop;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

pub(super) struct DepthMaterial {
    pub(super) root: Com,
    pub(super) pso: Com,
    descriptors: ID3D12DescriptorHeap,
    array_sample: Option<[u32; 2]>,
    _image: Com,
}

fn check<T>(label: &str, result: windows::core::Result<T>) -> Result<T> {
    result.map_err(|e| {
        UeeError::ResourceUnavailable(format!("{label}: HRESULT 0x{:08X}", e.code().0 as u32))
    })
}

impl DepthMaterial {
    pub(super) fn new(gpu: &mut Gpu, rgba: &[[u8; 4]; 4]) -> Result<Self> {
        Self::upload(gpu, 2, 1, 1, &[rgba], None)
    }

    pub(super) fn new_array(
        gpu: &mut Gpu,
        layers: &[depth3d::DepthTextureLayer; 2],
        layer: u32,
        mip: u32,
    ) -> Result<Self> {
        if layer >= 2 || mip >= 2 {
            return Err(UeeError::InvalidState(
                "texture array: layer and mip must be 0 or 1".into(),
            ));
        }
        Self::upload(
            gpu,
            4,
            2,
            2,
            &[
                &layers[0].mip0,
                &layers[0].mip1,
                &layers[1].mip0,
                &layers[1].mip1,
            ],
            Some([layer, mip]),
        )
    }

    fn upload(
        gpu: &mut Gpu,
        size: u32,
        layers: u16,
        mips: u16,
        rgba: &[&[[u8; 4]]],
        array_sample: Option<[u32; 2]>,
    ) -> Result<Self> {
        let device_raw = gpu.device.raw();
        let device =
            unsafe { ID3D12Device::from_raw_borrowed(&device_raw) }.expect("owned device pointer");
        let is_array = array_sample.is_some();
        let root = Self::root(device, is_array)?;
        let vs = compile("vs_textured_depth", "vs_5_0")?;
        let ps = compile(
            if is_array {
                "ps_textured_array_depth"
            } else {
                "ps_textured_depth"
            },
            "ps_5_0",
        )?;
        let depth = DepthDesc {
            enable: 1,
            write_mask: DEPTH_WRITE_ALL,
            func: CMP_LESS_EQUAL,
            stencil: 0,
            read_mask: 0xff,
            write_mask_s: 0xff,
            front: stencil_keep(),
            back: stencil_keep(),
        };
        let pso = Gpu::pso_ex(
            &gpu.device,
            &root,
            vs.bytes(),
            ps.bytes(),
            depth,
            FORMAT_D32_FLOAT,
            "textured depth",
        )?;
        let image = gpu.committed(
            1,
            &ResourceDesc {
                dim: 3,
                align: 0,
                width: size.into(),
                height: size,
                depth: layers,
                mips,
                format: FORMAT_RGBA8_UNORM,
                sample: SampleDesc {
                    count: 1,
                    quality: 0,
                },
                layout: 0,
                flags: 0,
            },
            STATE_COPY_DEST,
            None,
        )?;
        let image_raw = image.raw();
        let view = unsafe { ID3D12Resource::from_raw_borrowed(&image_raw) }
            .expect("owned texture pointer");
        let count = u32::from(layers) * u32::from(mips);
        let mut footprints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count as usize];
        let mut rows = vec![0; count as usize];
        let mut row_bytes = vec![0; count as usize];
        let mut total = 0;
        unsafe {
            device.GetCopyableFootprints(
                &view.GetDesc(),
                0,
                count,
                0,
                Some(footprints.as_mut_ptr()),
                Some(rows.as_mut_ptr()),
                Some(row_bytes.as_mut_ptr()),
                Some(&mut total),
            );
        }
        if total == 0 || total > isize::MAX as u64 || rgba.len() != count as usize {
            return Err(UeeError::ResourceUnavailable(
                "invalid RGBA8 upload footprint count or size".into(),
            ));
        }
        for (i, fp) in footprints.iter().enumerate() {
            let dimension = (size >> (i % usize::from(mips))).max(1);
            let bytes = u64::from(dimension * 4);
            let pitch = u64::from(fp.Footprint.RowPitch);
            let end = fp
                .Offset
                .checked_add(u64::from(dimension - 1) * pitch + bytes);
            if rows[i] != dimension
                || row_bytes[i] != bytes
                || pitch < bytes
                || end.is_none_or(|end| end > total)
                || fp.Footprint.Width != dimension
                || fp.Footprint.Height != dimension
                || fp.Footprint.Depth != 1
                || fp.Footprint.Format != DXGI_FORMAT_R8G8B8A8_UNORM
                || rgba[i].len() != (dimension * dimension) as usize
            {
                return Err(UeeError::ResourceUnavailable(format!(
                    "invalid RGBA8 upload footprint {i}"
                )));
            }
        }
        let upload = gpu.committed(
            2,
            &ResourceDesc {
                dim: 1,
                align: 0,
                width: total,
                height: 1,
                depth: 1,
                mips: 1,
                format: 0,
                sample: SampleDesc {
                    count: 1,
                    quality: 0,
                },
                layout: 1,
                flags: 0,
            },
            D3D12_RESOURCE_STATE_GENERIC_READ.0 as u32,
            None,
        )?;
        let descriptors: ID3D12DescriptorHeap = unsafe {
            let descriptors: ID3D12DescriptorHeap = check(
                "CreateDescriptorHeap(texture SRV)",
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    ..Default::default()
                }),
            )?;
            let array_view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                        MipLevels: u32::from(mips),
                        ArraySize: u32::from(layers),
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(
                view,
                is_array.then_some(&array_view as *const _),
                descriptors.GetCPUDescriptorHandleForHeapStart(),
            );
            let upload_raw = upload.raw();
            let buffer =
                ID3D12Resource::from_raw_borrowed(&upload_raw).expect("owned upload pointer");
            let mut p = out();
            check(
                "Map(texture upload)",
                buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut p)),
            )?;
            for (i, fp) in footprints.iter().enumerate() {
                let pitch = fp.Footprint.RowPitch as usize;
                for (y, row) in rgba[i]
                    .as_flattened()
                    .chunks_exact(row_bytes[i] as usize)
                    .enumerate()
                {
                    let dst = p.cast::<u8>().add(fp.Offset as usize + y * pitch);
                    std::ptr::copy_nonoverlapping(row.as_ptr(), dst, row.len());
                }
            }
            buffer.Unmap(
                0,
                Some(&D3D12_RANGE {
                    Begin: 0,
                    End: total as usize,
                }),
            );

            let a: ID3D12CommandAllocator = check(
                "CreateCommandAllocator(texture upload)",
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT),
            )?;
            let l: ID3D12GraphicsCommandList = check(
                "CreateCommandList(texture upload)",
                device.CreateCommandList(
                    0,
                    D3D12_COMMAND_LIST_TYPE_DIRECT,
                    &a,
                    None::<&ID3D12PipelineState>,
                ),
            )?;
            let mut dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(view.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0::default(),
            };
            let mut src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(buffer.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0::default(),
            };
            // Single-plane D3D12 subresource order: mip + layer * mip_count.
            for (i, fp) in footprints.into_iter().enumerate() {
                dst.Anonymous.SubresourceIndex = i as u32;
                src.Anonymous.PlacedFootprint = fp;
                l.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            }
            drop(ManuallyDrop::into_inner(src.pResource));
            drop(ManuallyDrop::into_inner(dst.pResource));
            let l = Com(l.into_raw());
            let barrier: unsafe extern "system" fn(P, u32, *const TransitionBarrier) = l.f(26);
            barrier(
                l.raw(),
                1,
                &TransitionBarrier {
                    ty: 0,
                    flags: 0,
                    res: image.raw(),
                    sub: ALL_SUBRESOURCES,
                    before: STATE_COPY_DEST,
                    after: D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 as u32,
                },
            );
            let close: unsafe extern "system" fn(P) -> HRESULT = l.f(9);
            hr("Close(texture upload)", close(l.raw()))?;
            gpu.queue.execute(&[l.raw()]);
            gpu.signal_and_wait()?;
            descriptors
        };
        Ok(Self {
            root,
            pso,
            descriptors,
            array_sample,
            _image: image,
        })
    }

    fn root(device: &ID3D12Device, is_array: bool) -> Result<Com> {
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: u32::from(is_array),
            ..Default::default()
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: 0,
                        Num32BitValues: DEPTH_ROOT_CONSTANTS,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: 1,
                        pDescriptorRanges: &range,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 1,
                        RegisterSpace: 0,
                        Num32BitValues: 2,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            MaxLOD: if is_array { 1.0 } else { 0.0 },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: 2 + u32::from(is_array),
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            ..Default::default()
        };
        unsafe {
            let mut blob = None;
            check(
                "D3D12SerializeRootSignature(texture)",
                D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None),
            )?;
            let blob = blob.ok_or_else(|| {
                UeeError::ResourceUnavailable("missing texture root signature blob".into())
            })?;
            let bytes =
                std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
            let root: ID3D12RootSignature = check(
                "CreateRootSignature(texture)",
                device.CreateRootSignature(0, bytes),
            )?;
            Ok(Com(root.into_raw()))
        }
    }

    pub(super) unsafe fn bind(&self, list: &Com) {
        let raw = list.raw();
        let list =
            ID3D12GraphicsCommandList::from_raw_borrowed(&raw).expect("owned command list pointer");
        list.SetDescriptorHeaps(&[Some(self.descriptors.clone())]);
        list.SetGraphicsRootDescriptorTable(
            1,
            self.descriptors.GetGPUDescriptorHandleForHeapStart(),
        );
        if let Some(selection) = self.array_sample {
            list.SetGraphicsRoot32BitConstants(2, 2, selection.as_ptr().cast(), 0);
        }
    }
}
